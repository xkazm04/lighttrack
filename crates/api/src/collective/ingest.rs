//! `POST /v1/collective/ingest` — a hub receives a digest from a contributor and stores it (gated by
//! `LIGHTTRACK_COLLECTIVE_ACCEPT`; off by default).
//!
//! This module owns the *transaction*: gate, identity, rate limit, fold, replace-the-source's-set,
//! sweep, and the disclosure ack. What makes a single contributed entry acceptable is
//! [`super::sanitize`]'s job; re-aggregating the entries whose keys collide after the clamp is
//! [`super::fold`]'s.

use axum::{extract::State, http::HeaderMap, Json};
use lighttrack_core::time::Timestamp;
use serde::Serialize;

use lighttrack_core::{
    CollectiveDigest, CollectiveEntry, DIGEST_SCHEMA_VERSION, MIN_SCHEMA_VERSION,
};

use crate::error::ApiError;
use crate::state::{spawn_db, AppState};

use super::fold::fold_entries;
use super::identity::resolve_contributor;
use super::sanitize::{sanitize_entry, Reject};

/// Hard cap on entries accepted from one contributor, so a malformed/abusive digest can't blow up.
const MAX_ENTRIES: usize = 5000;

#[derive(Serialize)]
pub(crate) struct IngestAck {
    /// The **hub-derived** identity this contribution landed under (from the bearer key, not the body).
    contributor_id: String,
    accepted: usize,
    /// Entries dropped as malformed / identity-less (empty provider, model, or task_type).
    skipped: usize,
    /// Entries dropped for failing the hub's enforced k-anonymity floor (`n_cases < min_cases`).
    dropped_under_min: usize,
    /// Entries refused as not-believable benchmark results (see [`super::sanitize::implausible`]) — a
    /// claim of a billion cases is disclosed back to the contributor, never silently absorbed into a
    /// merged row.
    rejected_implausible: usize,
    /// Entries whose contributed `task_type` was outside the published vocabulary and was therefore
    /// clamped to `general`. Disclosed because the clamp *narrows what the contributor sees on the
    /// board*: a bucket it pushed under its own name reappears merged into `general`, and a counter is
    /// the difference between that being a documented hub policy and looking like lost data.
    clamped_task_type: usize,
    /// Entries absorbed into an earlier entry sharing `(provider, model, task_type)` — after the
    /// clamp, two invented labels are one bucket. Their cases, runs and quality are **folded**
    /// (see [`super::fold`]); before the fold existed the store's upsert resolved the collision
    /// last-writer-wins and the earlier entry's evidence vanished with nothing said.
    folded_duplicates: usize,
}

/// Hub side: accept a contributor's digest and replace its stored entry set — one store call, so a
/// bucket that fell below the floor doesn't linger and a backend with transactions turns the set
/// over atomically. Off unless `LIGHTTRACK_COLLECTIVE_ACCEPT` is set.
///
/// Hardening: the contributor identity is **derived from a credential the hub issued**, never trusted
/// from the request body — so a poster can only ever replace *its own* set, and cannot mint identities
/// to defeat `min_contributors` (see [`resolve_contributor`]). Contribution needs a key whose project
/// carries `collective_opt_in`; an uncredentialed push is refused unless
/// `LIGHTTRACK_COLLECTIVE_ALLOW_ANON=1`, in which case it lands under one shared `anonymous` identity
/// with a loud warning. The hub also re-enforces its own k-anonymity floor
/// (`LIGHTTRACK_COLLECTIVE_MIN_CASES`), dropping under-k buckets rather than trusting the poster's floor.
pub(crate) async fn post_ingest(
    State(st): State<AppState>,
    headers: HeaderMap,
    Json(digest): Json<CollectiveDigest>,
) -> Result<Json<IngestAck>, ApiError> {
    if !st.collective.accept {
        return Err(ApiError::forbidden(
            "this instance does not accept collective contributions (set LIGHTTRACK_COLLECTIVE_ACCEPT=1)",
        ));
    }
    if !(MIN_SCHEMA_VERSION..=DIGEST_SCHEMA_VERSION).contains(&digest.schema_version) {
        return Err(ApiError::bad_request(format!(
            "unsupported digest schema_version {} (this hub accepts v{MIN_SCHEMA_VERSION}..=v{DIGEST_SCHEMA_VERSION})",
            digest.schema_version
        )));
    }

    // Identity comes from a hub-issued credential; the body's `contributor_id` is ignored (wire compat).
    let contributor = resolve_contributor(&st, &headers).await?;

    let min_cases = st.collective.min_cases;
    let now = Timestamp::now();
    enforce_min_interval(&st, &contributor, now).await?;
    let mut skipped = 0usize;
    let mut rejected_implausible = 0usize;
    let mut clamped_task_type = 0usize;
    let clamped: Vec<CollectiveEntry> = digest
        .entries
        .into_iter()
        .filter_map(
            |e| match sanitize_entry(&contributor, e, now, &st.collective.aliases) {
                Err(Reject::Malformed) => {
                    skipped += 1;
                    None
                }
                Err(Reject::Implausible) => {
                    rejected_implausible += 1;
                    None
                }
                Ok(s) => {
                    if s.task_type_clamped {
                        clamped_task_type += 1;
                    }
                    Some(s.entry)
                }
            },
        )
        .collect();
    // Fold BEFORE the floor and before `MAX_ENTRIES`, and before the single store call. Two reasons,
    // and the order matters for both: the store's upsert key is exactly what the clamp now makes
    // collide, so an unfolded list loses a bucket's evidence to last-writer-wins; and a floor applied
    // to the pre-fold list would judge a bucket by a fragment of itself, which is how a contributor
    // could keep a sub-floor bucket on the board by splitting it across invented labels.
    let (folded, folded_duplicates) = fold_entries(clamped);
    let mut dropped_under_min = 0usize;
    let entries: Vec<CollectiveEntry> = folded
        .into_iter()
        .filter(|ce| {
            let keep = ce.n_cases >= min_cases;
            if !keep {
                dropped_under_min += 1;
            }
            keep
        })
        .take(MAX_ENTRIES)
        .collect();
    let accepted = entries.len();

    let store = st.store.clone();
    let contrib = contributor.clone();
    let cutoff = st.collective.retention_cutoff(now);
    // ONE store call, so a backend with transactions turns the whole set over atomically and the
    // retention sweep rides the same pass. The previous shape — a delete, then N upserts, each
    // acquiring its own connection — could be interrupted between any two of them, leaving a
    // contributor's stored set a mixture of the old push and the new one. That is worse than a
    // failed ingest: the merged leaderboard would publish the mixture as the collective's opinion.
    let ack =
        spawn_db(move || store.replace_collective_contribution(&contrib, &entries, cutoff)).await?;
    if !ack.atomic {
        // Not fatal — the write did land — but the operator should know this backend cannot promise
        // the set is coherent if it crashes mid-replacement.
        tracing::warn!(
            contributor = %contributor,
            deleted = ack.deleted,
            inserted = ack.inserted,
            "collective contribution was replaced non-atomically; a crash mid-write could have \
             left a partial set"
        );
    }

    Ok(Json(IngestAck {
        contributor_id: contributor,
        accepted,
        skipped,
        dropped_under_min,
        rejected_implausible,
        clamped_task_type,
        folded_duplicates,
    }))
}

/// Bound how finely a hub operator can difference a contributor over time.
///
/// Ingest is delete-then-replace under a stable source id, so successive pushes are a changelog of a
/// contributor's private benchmark suite: a new `task_type` appearing, a cost moving 30%, a bucket
/// vanishing. Nothing in the payload leaks that — the *sequence* does. A minimum interval makes the
/// changelog coarse; `0` (default) leaves it off, which is why the exposure is also documented for
/// both sides in `docs/BENCHMARK_FRAMEWORK.md` rather than being quietly relied on.
async fn enforce_min_interval(
    st: &AppState,
    contributor: &str,
    now: Timestamp,
) -> Result<(), ApiError> {
    let hours = st.collective.min_interval_hours;
    if hours == 0 {
        return Ok(());
    }
    let store = st.store.clone();
    let who = contributor.to_string();
    // A keyed read: this used to decode every entry in the table — every contributor's, every
    // model's — to find one contributor's newest timestamp, on every single push.
    let last = spawn_db(move || store.latest_collective_receipt(&who)).await?;
    let Some(last) = last else { return Ok(()) };
    let next = last + lighttrack_core::time::Duration::hours(hours as i64);
    if now < next {
        let secs = (next - now).num_seconds().max(1) as u64;
        return Err(ApiError::rate_limited(format!(
            "this hub accepts one contribution per source every {hours}h (frequent re-pushes let a hub \
             operator difference your private benchmark suite); retry in {secs}s"
        ))
        .retry_after(Some(secs)));
    }
    Ok(())
}
