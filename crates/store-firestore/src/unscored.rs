//! The online scorer's work list. Firestore has no server-side anti-join, so this walks the
//! project's events newest-first in `ts` windows, probing each page's ids for a score, until `limit`
//! unscored events are found or the collection is exhausted. The trait default reads one page and
//! filters afterwards, which answers "nothing to do" whenever the newest page is entirely scored.

use std::collections::HashSet;

use serde_json::{json, Value};

use lighttrack_core::LlmEvent;
use lighttrack_store::{Result, StoreError};

use crate::codec::fmt_ts;
use crate::events::{from_fields, project_filter, COLL};
use crate::rest::Rest;
use crate::scores::scored_event_ids;

/// Most events one call will examine. Each is a document read plus a score probe, so an unbounded
/// walk over an all-scored history would be an unbounded bill. Reaching it with nothing found is
/// reported as an error, never as an empty (= "done") list.
const SCAN_BOUND: usize = 5_000;

pub(crate) fn list_unscored(
    rest: &Rest,
    project: Option<&str>,
    prompt: Option<&str>,
    limit: usize,
) -> Result<Vec<LlmEvent>> {
    let page = limit.saturating_mul(4).clamp(50, 500);
    let mut out: Vec<LlmEvent> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut before: Option<String> = None;
    let mut scanned = 0usize;
    while out.len() < limit && scanned < SCAN_BOUND {
        let mut filters = project_filter(project);
        if let Some(b) = &before {
            // `<=`, deduped by id below: events sharing the boundary `ts` must not be skipped.
            filters.push(("ts", "LESS_THAN_OR_EQUAL", json!(b)));
        }
        let docs = rest.query(COLL, &filters, Some(("ts", true)), Some(page))?;
        if docs.is_empty() {
            return Ok(out);
        }
        let events = docs
            .iter()
            .map(from_fields)
            .collect::<Result<Vec<LlmEvent>>>()?;
        let fresh: Vec<LlmEvent> = events
            .iter()
            .filter(|e| seen.insert(e.id.clone()))
            .cloned()
            .collect();
        if fresh.is_empty() {
            // A page made only of events already seen (more than `page` rows share one `ts`).
            return Ok(out);
        }
        before = events.last().map(|e| fmt_ts(e.ts));
        scanned += fresh.len();
        let wanted: Vec<LlmEvent> = fresh
            .into_iter()
            .filter(|e| match prompt {
                None => true,
                Some(t) => e.metadata.get("prompt").and_then(Value::as_str) == Some(t),
            })
            .collect();
        let ids: Vec<String> = wanted.iter().map(|e| e.id.clone()).collect();
        let scored: HashSet<String> = scored_event_ids(rest, None, &ids)?.into_iter().collect();
        out.extend(wanted.into_iter().filter(|e| !scored.contains(&e.id)));
        if events.len() < page {
            return Ok(out.into_iter().take(limit).collect());
        }
    }
    if out.is_empty() && scanned >= SCAN_BOUND {
        return Err(StoreError::Other(format!(
            "list_unscored_events examined {SCAN_BOUND} events without finding an unscored one; \
             not reporting that as an empty work list"
        )));
    }
    Ok(out.into_iter().take(limit).collect())
}
