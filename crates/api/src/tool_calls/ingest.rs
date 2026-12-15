//! The write path for tool calls, reached only from the OTLP door.
//!
//! The same boundary an event meets, minus the parts that are about LLM traffic: the key must hold
//! the `ingest` scope, the project resolves exactly as on `POST /v1/events` (a project key forces
//! its own), a disabled project records nothing, and payloads are redacted by the project's policy
//! and the scrub. There is **no limits admission and no pricing**: a tool call is not an LLM call,
//! and D4's caps are about LLM traffic.

use axum::http::HeaderMap;
use lighttrack_core::time::Timestamp;

use lighttrack_core::{Scope, ToolCall};
use lighttrack_store::StoreError;

use crate::error::{ApiError, ErrorCode};
use crate::guards::{authenticate, resolve_ingest_project_ensuring};
use crate::state::{project_policy_for, spawn_db, AppState};

/// Longest `server` or `tool` accepted; a longer one is a malformed span, not a name.
const MAX_NAME: usize = 256;

/// One tool call's outcome, keyed by the caller's index (the span's position in the export).
pub(crate) struct Written {
    pub(crate) index: usize,
    pub(crate) id: String,
    /// `None` when stored (or already stored: a re-exported span); else `(code, reason)`.
    pub(crate) refused: Option<(&'static str, String)>,
}

pub(crate) async fn write(
    st: &AppState,
    headers: &HeaderMap,
    calls: Vec<(usize, ToolCall)>,
) -> Result<Vec<Written>, ApiError> {
    let principal = authenticate(st, headers).await?;
    crate::auth_scopes::ensure_scope(&principal, Scope::Ingest)?;
    let now = Timestamp::now();
    let mut out = Vec::with_capacity(calls.len());
    let mut ready: Vec<(usize, ToolCall)> = Vec::with_capacity(calls.len());
    for (index, mut c) in calls {
        let refuse = |code: &'static str, reason: String| Written {
            index,
            id: c.id.clone(),
            refused: Some((code, reason)),
        };
        if c.tool.len() > MAX_NAME || c.server.len() > MAX_NAME {
            out.push(refuse(
                "bad_request",
                format!("tool and server names are at most {MAX_NAME} characters"),
            ));
            continue;
        }
        let pid = match resolve_ingest_project_ensuring(st, &principal, &c.project_id).await {
            Ok(p) => p,
            Err(e) => {
                out.push(refuse("bad_request", e.to_string()));
                continue;
            }
        };
        let policy = match project_policy_for(st, &pid).await {
            Ok(p) => p,
            Err(e) => {
                tracing::error!(project_id = %pid, error = %e, "tool call: no project policy");
                out.push(refuse(
                    "internal",
                    "could not resolve project policy (see server logs)".into(),
                ));
                continue;
            }
        };
        if !policy.enabled {
            out.push(refuse(
                ErrorCode::ProjectDisabled.as_str(),
                crate::events::disabled_project_msg(&pid),
            ));
            continue;
        }
        c.project_id = pid;
        c.received_at = now;
        c.api_key_id = principal.key_id().map(str::to_string);
        super::redact::redact_tool_call(&st.redact, &mut c, policy.redaction);
        ready.push((index, c));
    }
    if ready.is_empty() {
        return Ok(out);
    }
    let (indexes, batch): (Vec<usize>, Vec<ToolCall>) = ready.into_iter().unzip();
    let store = st.store.clone();
    let (batch, results) = spawn_db(move || {
        let r = store.insert_tool_calls(&batch);
        Ok((batch, r))
    })
    .await?;
    for ((index, c), r) in indexes.into_iter().zip(batch).zip(results) {
        let refused = match r {
            // Ids are `<traceId>-<spanId>`: a duplicate is the exporter retrying, and the row it
            // describes is already stored.
            Ok(()) | Err(StoreError::Conflict(_)) => None,
            Err(StoreError::Unsupported(what)) => {
                Some(("unsupported", format!("this store does not record {what}")))
            }
            Err(e) => {
                tracing::error!(tool_call = %c.id, error = %e, "tool call insert failed");
                Some(("internal", "store failure (see server logs)".to_string()))
            }
        };
        out.push(Written {
            index,
            id: c.id,
            refused,
        });
    }
    Ok(out)
}
