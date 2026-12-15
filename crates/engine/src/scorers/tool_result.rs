//! The `tool_call` kind's lane-2 part, `result`: what the matched calls *returned*, against each
//! expected call's `result` constraints (JSON Pointer → one-operator constraint).
//!
//! Only a harness that executes calls (an `/eval` HTTP target) produces results, so a constraint
//! on a call that was recorded as an intent, returned an error, or carries no result is not met,
//! and the reason says which. A wrong tool earns no result credit, like `args`.

use lighttrack_core::{result_at, CandidateCall, CandidateCalls, ExpectedCalls};

use super::tool_call::{satisfied, Matching, PartScore};

/// Score the `result` part. `name_ok` is the `name` part's verdict on the same matching.
pub(super) fn score(
    exp: &ExpectedCalls,
    cand: &CandidateCalls,
    m: &Matching,
    name_ok: bool,
) -> Result<PartScore, String> {
    if !name_ok {
        return Ok(PartScore {
            score: 0.0,
            detail: "the expected tools were not called, so no result credit".into(),
        });
    }
    let (mut ok, mut total, mut misses) = (0usize, 0usize, Vec::new());
    for (ei, ci) in &m.pairs {
        let want = &exp.calls[*ei];
        let call = &cand.tool_calls[*ci];
        for (at, con) in want.result.iter().filter(|(_, c)| c.constrains()) {
            total += 1;
            match unmet(call) {
                Some(why) => misses.push(format!("{}{at} ({why})", want.name)),
                None => {
                    let mut decoded = None;
                    let value = call
                        .result
                        .as_ref()
                        .and_then(|r| result_at(r, at, &mut decoded));
                    if satisfied(con, value)? {
                        ok += 1;
                    } else {
                        misses.push(format!("{}{at}", want.name));
                    }
                }
            }
        }
    }
    let score = if total == 0 {
        1.0
    } else {
        ok as f64 / total as f64
    };
    let detail = if total == 0 {
        "no result constraints on the matched calls".to_string()
    } else if misses.is_empty() {
        format!("{ok}/{total} result constraints hold")
    } else {
        format!(
            "{ok}/{total} result constraints hold; missed {}",
            misses.join(", ")
        )
    };
    Ok(PartScore { score, detail })
}

/// Why a call has no result a constraint could hold on, if it has none.
fn unmet(call: &CandidateCall) -> Option<&'static str> {
    if call.intent {
        Some("recorded as an intent, not executed")
    } else if call.is_error {
        Some("the call returned an error")
    } else if call.result.is_none() {
        Some("no result: the target did not execute the call")
    } else {
        None
    }
}
