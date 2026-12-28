//! `POST /v1/traces/:id/score` — record a judge verdict for a whole trace (or one of its spans).
//!
//! Split from `traces.rs` (the read side). The verdict keeps the caller's `rubric_id` and its
//! per-dimension `detail` (WP7): both used to be dropped at this door, which made a dimension-level
//! calibration of a trace judge impossible — only the overall number survived.

use axum::{
    extract::{Path, State},
    http::HeaderMap,
    Json,
};
use lighttrack_core::time::Timestamp;
use serde::Deserialize;

use lighttrack_core::{
    new_id, LlmEvent, Score, ScoreDetail, TraceCoverage, TraceEvidence, TraceRef, TraceSpan,
};

use crate::error::ApiError;
use crate::guards::{authenticate, resolve_read_project};
use crate::state::{spawn_db, AppState};
use crate::traces::load_trace;

/// Body for scoring a whole trace — a judge verdict without the trace/project plumbing the caller
/// shouldn't have to repeat. `event_id` is optional: omit it to anchor the score to the trace's root
/// span (the whole-request judgment), or set it to attach the verdict to a specific call.
#[derive(Deserialize)]
pub(crate) struct TraceScoreBody {
    rubric: String,
    value: f64,
    #[serde(default = "one")]
    max: f64,
    #[serde(default)]
    pass: Option<bool>,
    #[serde(default)]
    reasoning: Option<String>,
    scored_by: String,
    #[serde(default)]
    cost_usd: Option<f64>,
    #[serde(default)]
    event_id: Option<String>,
    /// The rubric this verdict was judged under (a stored rubric's id, or a freeform contract's
    /// digest). Kept on the row so a trace verdict joins on its rubric like every other verdict.
    #[serde(default)]
    rubric_id: Option<String>,
    /// The judge's own provenance: per-dimension breakdown (`dimensions[]`: key, value, weight,
    /// floor, floor_hit, reasoning), agreement, sample accounting. The server owns `coverage` and
    /// `evidence_redacted_spans` and overwrites whatever a client sends for those two.
    #[serde(default)]
    detail: Option<ScoreDetail>,
    /// What the judge read: the root exchange (default), or every step of the trace. It decides
    /// which later changes make this verdict stale.
    #[serde(default)]
    evidence: TraceEvidence,
}

fn one() -> f64 {
    1.0
}

/// Record a score for a whole trace. The verdict anchors to the named `event_id`, or the trace's
/// root span when none is given.
pub(crate) async fn score_trace(
    State(st): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<TraceRef>,
    Json(body): Json<TraceScoreBody>,
) -> Result<Json<Score>, ApiError> {
    let p = authenticate(&st, &headers).await?;
    // Reads the trace, then writes a verdict about it — so both capabilities, and the same
    // `Ingest` the sibling `POST /v1/scores` door requires (a verdict is a recorded observation,
    // not a configuration change).
    crate::auth_scopes::ensure_scope(&p, lighttrack_core::Scope::Ingest)?;
    let scope = resolve_read_project(&p, None)?;
    let mut trace = load_trace(&st, scope.clone(), id.as_str()).await?;
    if !body.evidence.is_root() {
        // The digest must cover what the detail read will compare it with, tool calls included.
        trace.tool_calls = crate::tool_calls::trace_spans(&st, scope, id.as_str()).await?;
    }

    // Every span, not only the roots: `trace.spans` is a forest whose inner calls sit in
    // `children`. Walking the top level alone meant a per-call verdict on a nested span never
    // found its event, and a whole-trace verdict's evidence count covered the root spans only.
    let events = all_events(&trace.spans);
    if let Some(anchor) = body.event_id.as_deref() {
        // The anchor must be one of this trace's own spans: an id from elsewhere (another trace,
        // another project) used to be stored as the verdict's event_id unchecked.
        if !events.iter().any(|e| e.id == anchor) {
            return Err(ApiError::bad_request(format!(
                "event_id {anchor:?} is not a span of trace '{id}'"
            )));
        }
    }
    // Anchor to the requested call, else the trace's entry-point span.
    let event_id = body
        .event_id
        .or_else(|| trace.root_event_id().map(str::to_string));
    // A verdict anchored to the root is a judgment of the *whole trace*, so it records what it
    // judged: the trace has no end marker, and without this receipt a span landing a second later
    // silently widens the trace while the verdict stays put. A verdict pinned to a specific inner
    // call is a per-call score — whole-trace coverage would misdescribe it, so it gets none.
    // How mangled the judged evidence was. The judge reads the *stored* text, so a scrub that
    // rewrote a payload changed what was judged — a per-call verdict reports its own event's spans,
    // a whole-trace verdict the sum across the spans it covers. `None` (rather than 0) when no
    // covered event carried a stamp: "we do not know" is a weaker claim than "nothing was rewritten"
    // and must not be dressed up as it.
    let judged: Vec<&LlmEvent> = match event_id.as_deref() {
        Some(anchor) if Some(anchor) != trace.root_event_id() => {
            events.iter().copied().filter(|e| e.id == anchor).collect()
        }
        _ => events.clone(),
    };
    let evidence_redacted_spans = judged
        .iter()
        .filter_map(|e| e.redaction())
        .map(|r| r.spans)
        .reduce(|a, b| a.saturating_add(b));
    let whole_trace = event_id.is_some() && event_id.as_deref() == trace.root_event_id();
    if !whole_trace && !body.evidence.is_root() {
        return Err(ApiError::bad_request(
            "evidence 'trace' is a verdict on the whole trace: omit event_id, or name the root span",
        ));
    }
    let detail = merge_detail(
        body.detail,
        whole_trace.then(|| trace.coverage_of(body.evidence)),
        evidence_redacted_spans,
    );
    let score = Score {
        id: new_id(),
        project_id: trace.project_id.clone(),
        event_id,
        rubric: body.rubric,
        // The rubric the caller judged under. It used to be dropped here (`None`), so a trace
        // verdict could never be joined to its rubric or calibrated per rubric.
        rubric_id: body.rubric_id.filter(|r| !r.trim().is_empty()),
        kind: if whole_trace {
            lighttrack_core::ScoreKind::Trace
        } else {
            lighttrack_core::ScoreKind::Freeform
        },
        value: body.value,
        max: body.max,
        pass: body.pass,
        reasoning: body.reasoning,
        detail,
        // A trace score is an ad-hoc human/API verdict, not a benchmark case.
        run_id: None,
        case_index: None,
        scored_by: body.scored_by,
        cost_usd: body.cost_usd,
        created_at: Timestamp::now(),
    };

    // The same numeric contract POST /v1/scores enforces: a NaN or an over-max value must not
    // reach the alert window and the averages through this door either.
    crate::scores::validate_verdict(&score)?;
    let store = st.store.clone();
    let to_insert = score.clone();
    spawn_db(move || store.insert_score(&to_insert)).await?;
    st.alerts.record_score(&score);
    Ok(Json(score))
}

/// Every event in a span forest, depth-first — roots and their nested calls alike.
fn all_events(spans: &[TraceSpan]) -> Vec<&LlmEvent> {
    fn walk<'a>(spans: &'a [TraceSpan], out: &mut Vec<&'a LlmEvent>) {
        for s in spans {
            out.push(&s.event);
            walk(&s.children, out);
        }
    }
    let mut out = Vec::new();
    walk(spans, &mut out);
    out
}

/// The stored detail: the judge's own provenance (capped), with the two receipts only the server
/// can vouch for stamped over it. `None` when nothing is left to say.
fn merge_detail(
    client: Option<ScoreDetail>,
    coverage: Option<TraceCoverage>,
    evidence_redacted_spans: Option<u32>,
) -> Option<ScoreDetail> {
    let mut d = client.map(ScoreDetail::capped).unwrap_or_default();
    d.coverage = coverage;
    d.evidence_redacted_spans = evidence_redacted_spans;
    (!d.is_empty()).then_some(d)
}

#[cfg(test)]
mod tests {
    use super::*;
    use lighttrack_core::ScoreDim;

    fn dims() -> ScoreDetail {
        ScoreDetail {
            dimensions: vec![ScoreDim {
                key: "containment".into(),
                value: 0.5,
                weight: 40.0,
                floor: Some(0.5),
                ..Default::default()
            }],
            ..Default::default()
        }
    }

    #[test]
    fn the_judges_dimensions_survive_and_the_server_owns_the_receipts() {
        let mut client = dims();
        client.evidence_redacted_spans = Some(99); // a client cannot vouch for this
        let d = merge_detail(Some(client), None, Some(2)).expect("detail");
        assert_eq!(d.dimensions.len(), 1);
        assert_eq!(d.dimensions[0].floor, Some(0.5));
        assert_eq!(d.evidence_redacted_spans, Some(2));
        assert!(d.coverage.is_none());
    }

    #[test]
    fn nothing_to_say_stores_nothing() {
        assert!(merge_detail(None, None, None).is_none());
        assert!(merge_detail(Some(ScoreDetail::default()), None, None).is_none());
    }
}
