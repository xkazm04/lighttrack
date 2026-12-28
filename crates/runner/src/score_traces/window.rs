//! Which traces a cycle looks at: the settled window, the stable sample, and what already has a
//! verdict that still holds.

use anyhow::Result;
use lighttrack_core::time::{Duration, SecondsFormat, Timestamp};
use lighttrack_core::{TraceEvidence, TraceSummary};
use serde_json::Value;

use super::Params;
use crate::cli::Cli;
use crate::http::get_paged;
use crate::util::value_to_text;

/// Traces whose newest event is older than the settle window count as completed.
pub(super) fn settle_cutoff(settle_secs: i64) -> String {
    (Timestamp::now() - Duration::seconds(settle_secs)).to_rfc3339_opts(SecondsFormat::Nanos, true)
}

/// Walk settled traces newest-ended-first through the keyset window, cheap-filtering (already-scored
/// unknown here → `false`) down to the sample. Follows `X-Next-Cursor` until `limit` traces have been
/// considered or the pages run out.
pub(super) fn collect_sampled(
    cli: &Cli,
    http: &reqwest::blocking::Client,
    p: &Params,
    cutoff: &str,
) -> Result<Vec<TraceSummary>> {
    let mut out = Vec::new();
    let mut considered = 0usize;
    let mut cursor: Option<String> = None;
    let page = p.limit.clamp(1, 200);
    while considered < p.limit {
        let mut path = format!(
            "/v1/traces?project={}&until={}&limit={}",
            p.project, cutoff, page
        );
        if let Some(c) = &cursor {
            path.push_str(&format!("&cursor={c}"));
        }
        let (traces, next): (Vec<TraceSummary>, Option<String>) = get_paged(cli, http, &path)?;
        if traces.is_empty() {
            break;
        }
        for t in traces {
            if considered >= p.limit {
                break;
            }
            considered += 1;
            if should_score(
                &t.trace_id,
                t.status == "error",
                p.sample_every,
                p.errors_always,
                false,
            ) {
                out.push(t);
            }
        }
        match next {
            Some(c) => cursor = Some(c),
            None => break,
        }
    }
    Ok(out)
}

/// Is this trace already covered by a whole-trace verdict for this rubric?
///
/// A candidate verdict carries our `rubric` label anchored to the root event (the whole-trace anchor
/// `score-traces` posts to). It **covers** the trace unless the API reports it as materially stale.
///
/// "Material" is deliberately narrow, because re-scoring spends real money on an unbudgeted judge:
/// only `stale.reason == "changed"` — the judged root exchange itself differs from the one the
/// verdict fingerprinted — buys a fresh judge call. That is the case where re-judging is guaranteed
/// to send *different* text (the real root landing late, as an OTel parent span does; a streamed
/// output filling in after the settle window). A `"grown"` trace — extra spans, byte-identical root
/// exchange — would re-send an identical prompt for an identical verdict, so it is surfaced to the
/// operator on read and left alone here. A verdict with no coverage recorded (written before
/// coverage existed, or by an older API) reports no staleness and therefore still covers: the
/// pre-existing skip behaviour, never a retroactive spend.
///
/// One covering verdict is enough, so a corrected trace (stale verdict + fresh one) is not
/// re-scored again on the next cycle.
///
/// "This rubric" is the contract's **id** when the stored verdict carries one, not its name: a new
/// version of a rubric (`POST /v1/rubrics/:id/versions`) keeps the name and gets a new id, and a
/// verdict under the old version does not answer what the new one asks. Matching by name alone
/// left every new version unjudged on traces the old one had scored (`scored 0`), so a calibration
/// of the new version silently read the old verdicts. A verdict with no `rubric_id` (written
/// before verdicts cited one) still covers by name: never a retroactive spend.
pub(super) fn trace_already_scored(
    detail: &Value,
    label: &str,
    rubric_id: Option<&str>,
    root_id: &str,
) -> bool {
    trace_covered(detail, label, rubric_id, root_id, TraceEvidence::Root)
}

/// [`trace_already_scored`] for a verdict formed over `evidence`. A verdict over the root exchange
/// does not answer for the whole trace, nor the other way round: each covers its own kind.
pub(super) fn trace_covered(
    detail: &Value,
    label: &str,
    rubric_id: Option<&str>,
    root_id: &str,
    evidence: TraceEvidence,
) -> bool {
    detail
        .get("scores")
        .and_then(Value::as_array)
        .map(|scores| {
            scores.iter().any(|s| {
                let same_contract = match (s.get("rubric_id").and_then(Value::as_str), rubric_id) {
                    (Some(stored), Some(mine)) => stored == mine,
                    _ => s.get("rubric").and_then(Value::as_str) == Some(label),
                };
                same_contract
                    && evidence_of(s) == evidence
                    && s.get("event_id").and_then(Value::as_str) == Some(root_id)
                    && !verdict_superseded(s)
            })
        })
        .unwrap_or(false)
}

/// What a stored verdict read. Absent means the root exchange, as every older verdict did.
fn evidence_of(score: &Value) -> TraceEvidence {
    match score
        .pointer("/detail/coverage/evidence")
        .and_then(Value::as_str)
    {
        Some("trace") => TraceEvidence::Trace,
        _ => TraceEvidence::Root,
    }
}

/// True when the API says this verdict's judged content is no longer what the trace holds.
fn verdict_superseded(score: &Value) -> bool {
    score.pointer("/stale/reason").and_then(Value::as_str) == Some("changed")
}

/// Pull a span-event text field (`input`/`output`) as plain text, treating a missing or `null`
/// value as absent.
pub(super) fn text_field(event: &Value, key: &str) -> Option<String> {
    match event.get(key) {
        Some(v) if !v.is_null() => Some(value_to_text(v)),
        _ => None,
    }
}

/// Pure sampling policy: should this trace be judged this cycle?
///
/// - An already-scored trace (for this rubric) is never re-judged → idempotent.
/// - With `errors_always`, every error trace is judged regardless of the sample rate.
/// - Otherwise the trace is in the sample iff a stable hash of its id falls in the 1/`sample_every`
///   bucket — order-independent, so the same ~1/N subset is chosen each cycle (`sample_every` ≤ 1 =
///   every trace).
pub(super) fn should_score(
    trace_id: &str,
    is_error: bool,
    sample_every: usize,
    errors_always: bool,
    already_scored: bool,
) -> bool {
    if already_scored {
        return false;
    }
    if errors_always && is_error {
        return true;
    }
    let n = sample_every.max(1) as u64;
    fnv1a(trace_id).is_multiple_of(n)
}

/// Where a trace falls in the random slice: its stable hash, mixed. FNV leaves the high bits of
/// two ids that differ in their last character nearly equal, so ordering by it raw would follow
/// the ids of an application that numbers its traces.
pub(super) fn slice_rank(trace_id: &str) -> u64 {
    let mut z = fnv1a(trace_id);
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

/// FNV-1a 64-bit — a small, stable, dependency-free hash so the 1/N sample is reproducible across
/// processes (unlike `DefaultHasher`, whose output isn't guaranteed stable).
pub(super) fn fnv1a(s: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}
