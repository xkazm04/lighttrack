//! `GET /v1/failure-modes/summary` (M34): how often each mode of one frozen list was seen, since
//! when, and in which traces.
//!
//! Two kinds of number live here and must not be read as each other. `tagged` counts the traces
//! somebody chose to look at, and the screen chooses suspicious ones on purpose, so it is not a
//! rate. `estimated_share` is one: it reads only traces admitted by the random slice, and is left
//! out until there are enough of them. The answer says so in words, because the reader is often a
//! model that was handed the numbers and not this file.

use axum::{
    extract::{Query, State},
    http::HeaderMap,
    Json,
};
use lighttrack_core::time::{Date, Duration, Timestamp};
use serde::Deserialize;
use serde_json::{json, Value};
use std::cmp::Reverse;
use std::collections::BTreeMap;

use lighttrack_core::{FailureMode, FailureTaxonomy, TaxonomyStatus};
use lighttrack_store::{Scope, TaggedTrace, TaggedTraces};

use crate::error::ApiError;
use crate::guards::{authenticate, resolve_read_project, NO_PROJECT_MSG};
use crate::state::{spawn_db, AppState};

/// Fewest random traces a share is estimated from. At 30, a mode in a tenth of traffic is seen in
/// three of them, give or take two.
pub(crate) const MIN_RANDOM_TRACES: usize = 30;
const EXAMPLES: usize = 3;

#[derive(Debug, Clone, Copy, PartialEq)]
enum Bucket {
    Day,
    Week,
}

impl Bucket {
    fn as_str(self) -> &'static str {
        match self {
            Bucket::Day => "day",
            Bucket::Week => "week",
        }
    }

    /// The first day of the bucket holding `at`: its UTC day, or that week's Monday.
    fn start(self, at: Timestamp) -> Date {
        let day = at.date_naive();
        if self == Bucket::Day {
            return day;
        }
        // The Unix epoch was a Thursday, three days into its week.
        let since_epoch = day.start_of_day().timestamp().div_euclid(86_400);
        let into_week = (since_epoch + 3).rem_euclid(7);
        day.checked_add_signed(Duration::days(-into_week))
            .unwrap_or(day)
    }
}

#[derive(Deserialize)]
pub(crate) struct SummaryQuery {
    project: Option<String>,
    /// A taxonomy id. Omitted = the project's most recently frozen one.
    taxonomy: Option<String>,
    bucket: Option<String>,
}

pub(crate) async fn summary(
    State(st): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<SummaryQuery>,
) -> Result<Json<Value>, ApiError> {
    let p = authenticate(&st, &headers).await?;
    let project = resolve_read_project(&p, q.project.as_deref())?
        .ok_or_else(|| ApiError::bad_request(NO_PROJECT_MSG))?;
    let bucket = match q.bucket.as_deref() {
        None | Some("day") => Bucket::Day,
        Some("week") => Bucket::Week,
        Some(_) => return Err(ApiError::bad_request("bucket must be 'day' or 'week'")),
    };
    let (store, pid) = (st.store.clone(), project.clone());
    let lists = spawn_db(move || store.list_failure_taxonomies(Scope::Project(&pid), None)).await?;
    let chosen = match q.taxonomy.as_deref() {
        Some(id) => Some(lists.iter().find(|t| t.id == id).ok_or_else(|| {
            ApiError::not_found(format!(
                "failure taxonomy '{id}' not found in project '{project}'"
            ))
        })?),
        None => newest(&lists),
    };
    let Some(t) = chosen else {
        return Ok(Json(json!({
            "project_id": project,
            "state": "no_taxonomy",
            "note": "This project has no failure taxonomy, so nothing was counted. That is not a \
                     finding that nothing fails. Propose one with `lt-runner failures propose`.",
        })));
    };
    if t.status == TaxonomyStatus::Draft {
        return Ok(Json(json!({
            "project_id": project,
            "state": "draft_only",
            "taxonomy": head(t),
            "note": format!(
                "'{}' v{} is a draft, and traces are only tagged under a frozen list, so nothing \
                 was counted. Read it, then freeze it with `lt failures freeze {}`.",
                t.name, t.version, t.id
            ),
        })));
    }
    let (store, pid, tid) = (st.store.clone(), project.clone(), t.id.clone());
    let tagged = spawn_db(move || store.tagged_traces(&pid, &tid)).await?;
    Ok(Json(summarize(&project, t, &tagged, bucket)))
}

/// The most recently frozen list, or the newest draft when none was ever frozen.
fn newest(lists: &[FailureTaxonomy]) -> Option<&FailureTaxonomy> {
    lists
        .iter()
        .max_by_key(|t| (t.frozen_at, t.created_at, t.version))
}

fn head(t: &FailureTaxonomy) -> Value {
    let mut v = json!({
        "id": t.id, "name": t.name, "version": t.version, "status": t.status.as_str(),
        "modes": t.modes.len(), "traces_read": t.traces_read, "proposed_by": t.proposed_by,
    });
    if let Some(n) = t.last_new_mode_at {
        v["last_new_mode_at"] = json!(n);
    }
    if let Some(at) = t.frozen_at {
        v["frozen_at"] = json!(at);
    }
    if let Some(by) = &t.frozen_by {
        v["frozen_by"] = json!(by);
    }
    v
}

fn summarize(project: &str, t: &FailureTaxonomy, tagged: &TaggedTraces, bucket: Bucket) -> Value {
    let traces = &tagged.traces;
    let random = traces.iter().filter(|x| x.random).count();
    let mut modes: Vec<(usize, Value)> = t
        .modes
        .iter()
        .map(|m| mode_row(m, traces, random, bucket))
        .collect();
    // Most often seen first; the sort is stable, so ties keep the list's own order.
    modes.sort_by_key(|(n, _)| Reverse(*n));
    json!({
        "project_id": project,
        "state": if traces.is_empty() { "nothing_tagged" } else { "tagged" },
        "taxonomy": head(t),
        "bucket": bucket.as_str(),
        "traces_tagged": traces.len(),
        "none_fit": traces.iter().filter(|x| x.none_fit).count(),
        "clean": traces.iter().filter(|x| x.modes.is_empty() && !x.none_fit).count(),
        "random_traces": random,
        "random_admitted": tagged.random_admitted,
        "modes": modes.into_iter().map(|(_, v)| v).collect::<Vec<_>>(),
        "note": note(traces.len(), random, tagged.random_admitted),
    })
}

fn mode_row(
    m: &FailureMode,
    traces: &[TaggedTrace],
    random: usize,
    bucket: Bucket,
) -> (usize, Value) {
    let mut hits: Vec<(&TaggedTrace, f64)> = traces
        .iter()
        .filter_map(|x| {
            let hit = x.modes.iter().find(|h| h.key == m.key)?;
            Some((x, hit.score))
        })
        .collect();
    // The clearest cases are the ones worth opening: strongest first, then newest.
    hits.sort_by(|a, b| {
        b.1.total_cmp(&a.1)
            .then_with(|| b.0.seen_at.cmp(&a.0.seen_at))
            .then_with(|| a.0.trace_id.cmp(&b.0.trace_id))
    });
    let mut buckets: BTreeMap<Date, usize> = BTreeMap::new();
    for (x, _) in &hits {
        *buckets.entry(bucket.start(x.seen_at)).or_default() += 1;
    }
    let examples: Vec<&str> = hits
        .iter()
        .take(EXAMPLES)
        .map(|(x, _)| x.trace_id.as_str())
        .collect();
    let mut row = json!({
        "key": m.key,
        "title": m.title,
        "tagged": hits.len(),
        "example_trace_ids": examples,
        "buckets": buckets
            .iter()
            .map(|(d, n)| json!({ "start": d.to_string(), "count": n }))
            .collect::<Vec<_>>(),
    });
    let seen = || hits.iter().map(|(x, _)| x.seen_at);
    if let (Some(first), Some(last)) = (seen().min(), seen().max()) {
        row["first_seen"] = json!(first);
        row["last_seen"] = json!(last);
    }
    if random >= MIN_RANDOM_TRACES {
        let n = hits.iter().filter(|(x, _)| x.random).count();
        row["estimated_share"] = json!(n as f64 / random as f64);
    }
    (hits.len(), row)
}

fn note(tagged: usize, random: usize, admitted: u64) -> String {
    if tagged == 0 {
        return "The list is frozen and no trace has been tagged under it yet, so nothing was \
                counted. That is not a finding that nothing fails. Tag traces with `lt-runner \
                failures tag`."
            .to_string();
    }
    let mut out = "`tagged` counts traces that were picked for reading, most of them because they \
                   looked suspicious. It is not a rate and says nothing about how common a mode \
                   is in traffic."
        .to_string();
    if random >= MIN_RANDOM_TRACES {
        out.push_str(&format!(
            " `estimated_share` is: it uses only the {random} tagged traces that were picked at \
             random."
        ));
    } else {
        out.push_str(&format!(
            " No share of traffic is estimated: that needs {MIN_RANDOM_TRACES} tagged traces \
             picked at random, and there are {random}."
        ));
    }
    if admitted > random as u64 {
        out.push_str(&format!(
            " {} traces picked at random have not been tagged; if they were left out because they \
             passed, the shares are too high.",
            admitted - random as u64
        ));
    }
    out
}

#[cfg(test)]
#[path = "failure_modes_summary_tests.rs"]
mod tests;
