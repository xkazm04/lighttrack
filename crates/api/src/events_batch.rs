//! Batch event ingest: `POST /v1/events/batch`.
//!
//! Accepts a JSON array of events and returns a per-item result in the same order — multi-status
//! semantics under a single HTTP 200 (an item can be accepted, rejected for a limit breach, or invalid
//! while its siblings succeed, so no single status code fits the whole request). Each item runs the
//! exact same pipeline as the single-event path — auth, project scoping, validation, PII redaction,
//! cost-fill, and limit admission with alert fan-out — by sharing `events::prepare_event` /
//! `events_admission::on_admission`. The store call is one critical section (see [`Store::insert_events_checked`]) so a
//! batch cannot bypass a cap: admission for each item counts the previously-accepted items ahead of it.

use axum::{extract::State, http::HeaderMap};

mod types;
use lighttrack_core::LlmEvent;
use lighttrack_store::{Admission, StoreError};

use crate::auth::Principal;
use crate::error::{ApiError, ErrorCode};
use crate::events::candidate::{Candidate, EnvelopeJson, ParseFailure};
use crate::events::{disabled_project_msg, prepare_event, same_logical_event};
use crate::events_admission::{breach_reason, on_admission};
use crate::events_validate;
use crate::guards::{
    authenticate, ensure_dev_default_project, resolve_ingest_project, NO_PROJECT_MSG,
};
use crate::ingest_proximity::{Proximity, WithProximity};
use crate::shed::IngestPermit;
use crate::state::{spawn_db_held, AppState};
use lighttrack_store::Scope as TenantScope;

pub(crate) use types::{BatchItem, BatchResponse};

pub(crate) async fn post_batch(
    State(st): State<AppState>,
    headers: HeaderMap,
    held: IngestPermit,
    EnvelopeJson(body): EnvelopeJson,
) -> Result<WithProximity<BatchResponse>, ApiError> {
    let serde_json::Value::Array(raw) = body else {
        return Err(ApiError::bad_request(
            "batch body must be a JSON array of events",
        ));
    };
    // The caps are checked on the raw array, before any item is parsed: an oversized request is the
    // client's whole-request mistake and parsing 10k items first would only waste the work.
    if raw.is_empty() {
        return Err(ApiError::bad_request(
            "batch must contain at least one event",
        ));
    }
    let cap = events_validate::max_batch();
    if raw.len() > cap {
        return Err(ApiError::bad_request(format!(
            "batch of {} events exceeds the limit of {cap} (see LIGHTTRACK_MAX_BATCH)",
            raw.len()
        )));
    }
    // Each item parses on its own: one structurally malformed event is that item's `invalid`
    // result, not a rejection of its 499 healthy siblings.
    let items = raw.into_iter().map(Candidate::from_value).collect();
    ingest_items(st, headers, held, items).await
}

/// The batch pipeline over already-parsed items; the OTLP door calls it once per chunk. The caller
/// owns the size cap.
pub(crate) async fn ingest_items(
    st: AppState,
    headers: HeaderMap,
    held: IngestPermit,
    items: Vec<Result<Candidate, ParseFailure>>,
) -> Result<WithProximity<BatchResponse>, ApiError> {
    let principal = authenticate(&st, &headers).await?;
    // The ingest scope is a property of the KEY, not of any item: a read-only key fails every item
    // identically, and the single-event door answers that with a 403. Before this check the batch
    // path folded the refusal into the per-item project resolution and reported each item as
    // `bad_request: project_id is required` - the wrong code and a message about a field the
    // caller had in fact supplied.
    crate::auth_scopes::ensure_scope(&principal, lighttrack_core::Scope::Ingest)?;

    // Prepare every item up front (project scoping + validation + redaction + cost-fill). Invalid
    // items get their result now; valid ones are MOVED (not cloned — an 8 MiB batch of prompt/output
    // Value trees is expensive to deep-copy) into the insert set with their original index.
    let mut results: Vec<Option<BatchItem>> = Vec::with_capacity(items.len());
    let mut valid: Vec<LlmEvent> = Vec::new();
    let mut valid_idx: Vec<usize> = Vec::new();
    let mut valid_ts: Vec<bool> = Vec::new();
    // The dev default project is created-if-missing once per batch, not once per item: the ensure is
    // a store read, and a keyless 500-event dev batch was paying for 500 of them.
    let mut dev_default_ensured = false;
    for (i, item) in items.into_iter().enumerate() {
        let Candidate {
            mut ev,
            ts_supplied,
        } = match item {
            Ok(c) => c,
            Err(f) => {
                results.push(Some(BatchItem::Invalid {
                    index: i,
                    id: f.id,
                    code: ErrorCode::BadRequest.as_str(),
                    reason: f.reason,
                }));
                continue;
            }
        };
        let item_id = (!ev.id.is_empty()).then(|| ev.id.clone());
        // Same resolution as the single-event door, dev default included: a batching SDK must not be
        // the one client that still fails silently on a zero-config first run.
        let pid = match resolve_ingest_project(&principal, &ev.project_id) {
            Ok(p) => {
                if !dev_default_ensured
                    && matches!(principal, Principal::Dev)
                    && ev.project_id.trim().is_empty()
                {
                    ensure_dev_default_project(&st).await;
                    dev_default_ensured = true;
                }
                p
            }
            // The only failure mode: an admin (or an enforced-mode caller) left project_id blank.
            Err(_) => {
                results.push(Some(BatchItem::Invalid {
                    index: i,
                    id: item_id,
                    code: "bad_request",
                    reason: NO_PROJECT_MSG.to_string(),
                }));
                continue;
            }
        };
        // Per-item policy lookup is a cache hit after the first event of each project in the batch.
        let policy = match crate::state::project_policy_for(&st, &pid).await {
            Ok(p) => p,
            // Same rule as the store-error arm below: the raw error goes to the log, not the wire.
            Err(e) => {
                tracing::error!(index = i, project_id = %pid, error = %e, "batch item: could not resolve project policy");
                results.push(Some(BatchItem::Invalid {
                    index: i,
                    id: item_id,
                    code: "internal",
                    reason: "could not resolve project policy (see server logs)".to_string(),
                }));
                continue;
            }
        };
        if !policy.enabled {
            results.push(Some(BatchItem::Invalid {
                index: i,
                id: item_id,
                code: ErrorCode::ProjectDisabled.as_str(),
                reason: disabled_project_msg(&pid),
            }));
            continue;
        }
        match prepare_event(&st, &mut ev, &pid, principal.key_id(), policy.redaction) {
            Ok(()) => {
                valid_idx.push(i);
                valid_ts.push(ts_supplied);
                valid.push(ev);
                results.push(None); // filled after admission
            }
            Err(r) => results.push(Some(BatchItem::Invalid {
                index: i,
                id: item_id,
                code: r.code.as_str(),
                reason: r.message,
            })),
        }
    }

    // One critical section: admission for each item counts previously-accepted items of this batch.
    // `valid` is moved into the closure and handed back — not cloned a second time just to satisfy
    // the 'static bound.
    let (valid, admissions): (Vec<LlmEvent>, Vec<Result<Admission, _>>) = if valid.is_empty() {
        (valid, Vec::new())
    } else {
        let store = st.store.clone();
        spawn_db_held(held.clone(), move || {
            let admissions = store.insert_events_checked(&valid);
            Ok((valid, admissions))
        })
        .await?
    };

    // The batch answers multi-status, so the project's position cannot be a per-item field — it is
    // one fact about the project, not about item 7. Folded across the whole request and returned in
    // the shared `X-LightTrack-*` headers instead (worst ratio, worst shed, longest wait).
    let mut prox = Proximity::default();
    for (k, admission) in admissions.into_iter().enumerate() {
        let ev = &valid[k];
        let index = valid_idx[k];
        let item = match admission {
            Ok(a) => {
                let breached = on_admission(&st, ev, &a);
                let mut item_prox = Proximity::of(&a.statuses);
                if !a.admitted {
                    item_prox.retry_after_secs = a.retry_after_secs;
                }
                prox.merge(&item_prox);
                if a.admitted {
                    BatchItem::Accepted {
                        index,
                        id: ev.id.clone(),
                        cost_usd: ev.cost_usd,
                        duplicate: false,
                        breached,
                    }
                } else {
                    BatchItem::Rejected {
                        index,
                        id: ev.id.clone(),
                        code: "rate_limited",
                        reason: breach_reason(&a.statuses),
                        breached,
                        retry_after_secs: a.retry_after_secs,
                        shed: a.shed,
                    }
                }
            }
            // A duplicate id is a RETRY until proven otherwise: same logical payload → acknowledge
            // the original write as accepted+duplicate (nothing double-counted), so a client whose
            // batch timed out after the server committed can resend the whole batch safely.
            // A different payload under the same id is a true conflict.
            Err(StoreError::Conflict(_)) => {
                let store = st.store.clone();
                let id = ev.id.clone();
                // The read-back can itself fail. That is not a conflict — telling a client its
                // payload differs when we never managed to look at the stored one would send it
                // minting new ids for an event that is already recorded. Report the failure as
                // what it is, so the item is retried rather than rewritten.
                let sc = ev.project_id.clone();
                match spawn_db_held(held.clone(), move || {
                    store.get_event(TenantScope::Project(&sc), &id)
                })
                .await
                {
                    Ok(Some(s)) if same_logical_event(&s, ev, valid_ts[k]) => BatchItem::Accepted {
                        index,
                        id: ev.id.clone(),
                        cost_usd: s.cost_usd,
                        duplicate: true,
                        breached: Vec::new(),
                    },
                    Ok(_) => BatchItem::Invalid {
                        index,
                        id: Some(ev.id.clone()),
                        code: "conflict",
                        reason: format!(
                            "event '{}' already exists with a different payload",
                            ev.id
                        ),
                    },
                    Err(e) => {
                        tracing::error!(index, event_id = %ev.id, error = %e, "batch replay check: could not read the stored event");
                        BatchItem::Invalid {
                            index,
                            id: Some(ev.id.clone()),
                            code: "internal",
                            reason: "store error while checking for a replay (see server logs)"
                                .to_string(),
                        }
                    }
                }
            }
            // Any other per-item store failure is reported as invalid rather than aborting the
            // batch; siblings already committed stay committed. The raw store error goes to the log,
            // not the wire (it is an internal detail on the product's most public surface).
            Err(e) => {
                tracing::error!(index, event_id = %ev.id, error = %e, "batch item store error");
                BatchItem::Invalid {
                    index,
                    id: Some(ev.id.clone()),
                    code: "internal",
                    reason: "store error (see server logs)".to_string(),
                }
            }
        };
        results[index] = Some(item);
    }

    // Every slot is now filled (valid items from admission, invalid ones from preparation).
    let results: Vec<BatchItem> = results
        .into_iter()
        .map(|o| o.expect("slot filled"))
        .collect();
    let (mut accepted, mut rejected, mut invalid) = (0, 0, 0);
    for r in &results {
        match r {
            BatchItem::Accepted { .. } => accepted += 1,
            BatchItem::Rejected { .. } => rejected += 1,
            BatchItem::Invalid { .. } => invalid += 1,
        }
    }
    Ok(WithProximity::new(
        BatchResponse {
            accepted,
            rejected,
            invalid,
            results,
        },
        prox,
    ))
}
