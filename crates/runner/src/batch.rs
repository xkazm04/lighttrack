//! Packing cases into judge batches, and judging them.
//!
//! Batching is opt-in (`--batch N`) and its unit is "up to N cases, or fewer if they are large".
//! A fixed count alone is not safe: one case with a 200 KB output would blow the context and take
//! its whole batch down with it, so the packer also honours a size budget and a case that exceeds
//! the budget on its own is judged alone rather than dropped.
//!
//! The judged result is a `Vec<CaseResult>` in case order — exactly what the unbatched loop
//! produces — so printing, score posting and the scorecard downstream cannot tell the difference
//! except through the `batch_size` stamp each verdict carries.

use lighttrack_core::BenchmarkCase;
use lighttrack_core::Rubric;
use lighttrack_engine::{
    run_rubric_batch_accounted, run_rubric_judge_accounted, BatchCase, EngineConfig, Spend,
};

use crate::rubric::CaseResult;
use crate::runctl::RunControl;
use crate::util::parallel_map;

/// Roughly four characters per token. The packer only needs the right order of magnitude: it is
/// protecting against a case that is 100× the others, not tuning to the token.
const CHARS_PER_TOKEN: usize = 4;

/// Default ceiling on the case content in one batch, in characters (~50k tokens). Sized to leave
/// the model plenty of room for the rubric, the boundary contract and N verdicts' worth of output.
const DEFAULT_MAX_CHARS: usize = 200_000;

/// Budgeted output tokens per judged dimension, per case: a score plus a sentence of reasoning, with
/// room for a verbose judge. A high-effort model (`opus@xhigh`) writes several times more than a
/// terse one, which is exactly how a batch dies: the input fits, the *response* does not, the JSON
/// truncates, and the whole call is unparseable. Measured against that failure, not guessed.
const OUT_TOKENS_PER_DIM: usize = 220;

/// Default ceiling on a batch's projected response. Well under any current model's output limit,
/// because the cost of being wrong is losing every case in the batch at once.
const DEFAULT_MAX_OUT_TOKENS: usize = 16_000;

/// How many cases can share a call before their combined verdicts risk overrunning the response.
///
/// Output scales with `cases × llm_dimensions`, so a 6-dimension rubric packs far fewer cases than a
/// 1-dimension one at the same nominal `--batch`. Deterministic dimensions cost nothing here: they
/// are never narrated to the model and never appear in its response.
pub(crate) fn cases_per_response(rubric: &Rubric, max_out_tokens: usize) -> usize {
    let dims = rubric.dimensions.iter().filter(|d| d.kind.is_llm()).count();
    if dims == 0 {
        return usize::MAX; // nothing is asked of the model, so nothing can overrun
    }
    (max_out_tokens / (dims * OUT_TOKENS_PER_DIM)).max(1)
}

/// The response budget the packer sizes against: the operator's budget, held under the ceiling the
/// selected provider path will actually put on the wire (`wire`, from the engine), so a batch is
/// never planned whose projected response the request then truncates.
pub(crate) fn response_budget(configured: usize, wire: Option<u64>) -> usize {
    wire.map_or(configured, |w| {
        configured.min(usize::try_from(w).unwrap_or(usize::MAX))
    })
}

/// [`cases_per_response`] for the judge `jp`/`jm` will actually be sent to. The one entry both the
/// benchmark packer and the calibration clamp use, so they cannot disagree about the ceiling.
pub(crate) fn batch_limit(rubric: &Rubric, jp: &str, jm: &str) -> usize {
    let wire = lighttrack_engine::wire_output_ceiling(jp, jm);
    cases_per_response(rubric, response_budget(max_out_tokens_from_env(), wire))
}

/// How much of a batch's budget a case consumes.
fn case_chars(c: &BenchmarkCase) -> usize {
    c.input.len()
        + c.expected.as_deref().map_or(0, str::len)
        + c.output.as_deref().map_or(0, str::len)
}

/// Group the indices of judgeable cases into batches of at most `max_cases`, each under the size
/// budget. Cases without an output never enter a batch — they are not judged at all.
///
/// A case larger than the whole budget still gets its own batch: refusing to judge a big case, or
/// silently truncating it, would be a worse answer than spending one call on it.
pub(crate) fn plan(cases: &[BenchmarkCase], max_cases: usize, max_chars: usize) -> Vec<Vec<usize>> {
    let mut groups: Vec<Vec<usize>> = Vec::new();
    let mut cur: Vec<usize> = Vec::new();
    let mut cur_chars = 0usize;
    for (i, c) in cases.iter().enumerate() {
        if c.output.is_none() {
            continue;
        }
        let sz = case_chars(c);
        let full = cur.len() >= max_cases.max(1);
        let over = !cur.is_empty() && cur_chars + sz > max_chars;
        if full || over {
            groups.push(std::mem::take(&mut cur));
            cur_chars = 0;
        }
        cur.push(i);
        cur_chars += sz;
    }
    if !cur.is_empty() {
        groups.push(cur);
    }
    groups
}

/// The size budget, overridable for operators whose judge model has a smaller or larger window.
pub(crate) fn max_chars_from_env() -> usize {
    env_usize("LIGHTTRACK_BATCH_MAX_CHARS", DEFAULT_MAX_CHARS)
}

/// The response budget, overridable the same way.
pub(crate) fn max_out_tokens_from_env() -> usize {
    env_usize("LIGHTTRACK_BATCH_MAX_OUT_TOKENS", DEFAULT_MAX_OUT_TOKENS)
}

fn env_usize(key: &str, default: usize) -> usize {
    std::env::var(key)
        .ok()
        .and_then(|s| s.parse().ok())
        .filter(|n| *n > 0)
        .unwrap_or(default)
}

/// Estimated tokens of case content in a batch — reported so an operator can see what was packed.
pub(crate) fn est_tokens(cases: &[BenchmarkCase], group: &[usize]) -> usize {
    group.iter().map(|&i| case_chars(&cases[i])).sum::<usize>() / CHARS_PER_TOKEN
}

/// Judge every case in `cases` in batches of at most `batch`, returning one [`CaseResult`] per case
/// in input order.
///
/// A batch whose call fails as a whole (transport, or a response that attributed nothing) is retried
/// **unbatched**, so turning batching on can lose throughput but never cases. A case the batch simply
/// did not answer fails on its own and is not retried — the engine already gave it a repair re-ask.
#[allow(clippy::too_many_arguments)]
pub(crate) fn judge_batched(
    engine: &EngineConfig,
    jp: &str,
    jm: &str,
    rubric: &Rubric,
    cases: &[BenchmarkCase],
    samples: u32,
    jobs: usize,
    batch: usize,
    ctl: &RunControl,
) -> (Vec<CaseResult>, Spend) {
    // The operator asks for a batch size; the rubric decides what the response can actually carry.
    // Overrunning the output is the one failure that costs every case in the batch at once, so the
    // ceiling is enforced here rather than left as advice.
    let by_output = batch_limit(rubric, jp, jm);
    let effective = batch.min(by_output);
    if effective < batch {
        println!(
            "  batch reduced {batch} -> {effective}: {} LLM dimension(s) would push {batch} verdicts past the response budget",
            rubric.dimensions.iter().filter(|d| d.kind.is_llm()).count()
        );
    }
    let groups = plan(cases, effective, max_chars_from_env());
    let n_cases = cases.len();
    if let Some(first) = groups.first() {
        println!(
            "  batching: {} call(s) for {} judgeable case(s) (largest batch {}, ~{} tok)",
            groups.len(),
            groups.iter().map(Vec::len).sum::<usize>(),
            groups.iter().map(Vec::len).max().unwrap_or(0),
            est_tokens(cases, first)
        );
    }

    // Batches run concurrently up to `jobs`; the engine's per-batch sample loop stays sequential so
    // total concurrency stays bounded at --jobs, matching the unbatched path's contract.
    let judged: Vec<(Vec<(usize, CaseResult)>, Spend)> = parallel_map(groups.len(), jobs, |g| {
        let group = &groups[g];
        if ctl.cancelled() {
            let none = group.iter().map(|&i| (i, CaseResult::NoOutput)).collect();
            return (none, Spend::default());
        }
        let items: Vec<BatchCase<'_>> = group
            .iter()
            .map(|&i| BatchCase {
                input: &cases[i].input,
                expected: cases[i].expected.as_deref(),
                output: cases[i].output.as_deref().unwrap_or(""),
            })
            .collect();
        // What a batch that died whole had already burned: it belongs to no case, so it is returned
        // beside them and charged to the run.
        let mut orphan = Spend::default();
        let out = match run_rubric_batch_accounted(engine, jp, jm, rubric, &items, samples, 1) {
            Ok(per_case) => group
                .iter()
                .zip(per_case)
                .map(|(&i, r)| {
                    let cr = match r {
                        Ok(o) => CaseResult::Judged(Box::new(o)),
                        Err(f) => CaseResult::Errored(Box::new(f)),
                    };
                    (i, cr)
                })
                .collect(),
            // The batch itself died. Fall back to one call per case so a batching failure costs
            // throughput, never coverage.
            Err(e) => {
                orphan.add(&e.spend);
                eprintln!(
                    "  batch of {} failed ({e}); retrying those cases unbatched",
                    group.len()
                );
                group
                    .iter()
                    .map(|&i| {
                        let cr = judge_one(engine, jp, jm, rubric, &cases[i], samples, ctl);
                        (i, cr)
                    })
                    .collect()
            }
        };
        for _ in 0..group.len() {
            ctl.tick(n_cases);
        }
        (out, orphan)
    });

    // Rebuild case order. A case with no output was never planned into a group and stays NoOutput.
    let mut results: Vec<CaseResult> = (0..n_cases).map(|_| CaseResult::NoOutput).collect();
    let mut orphan = Spend::default();
    for (cases_judged, spend) in judged {
        orphan.add(&spend);
        for (i, r) in cases_judged {
            results[i] = r;
        }
    }
    (results, orphan)
}

/// One case, judged alone — the unbatched path, reused by the fallback.
fn judge_one(
    engine: &EngineConfig,
    jp: &str,
    jm: &str,
    rubric: &Rubric,
    case: &BenchmarkCase,
    samples: u32,
    ctl: &RunControl,
) -> CaseResult {
    if ctl.cancelled() {
        return CaseResult::NoOutput;
    }
    let Some(output) = case.output.as_deref() else {
        return CaseResult::NoOutput;
    };
    match run_rubric_judge_accounted(
        engine,
        jp,
        jm,
        rubric,
        &case.input,
        case.expected.as_deref(),
        output,
        samples,
        1,
    ) {
        Ok(o) => CaseResult::Judged(Box::new(o)),
        Err(f) => CaseResult::Errored(Box::new(f)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn case(output: Option<&str>, size: usize) -> BenchmarkCase {
        BenchmarkCase {
            id: None,
            holdout: false,
            input: "x".repeat(size),
            expected: None,
            output: output.map(|o| o.to_string()),
            difficulty: None,
            ..Default::default()
        }
    }

    fn rubric_with(llm_dims: usize) -> Rubric {
        let dims: Vec<_> = (0..llm_dims)
            .map(|i| serde_json::json!({ "key": format!("d{i}"), "description": "d", "weight": 1.0 }))
            .collect();
        serde_json::from_value(serde_json::json!({
            "name": "r", "threshold": 0.5, "dimensions": dims
        }))
        .unwrap()
    }

    /// Output scales with cases x dimensions, so a wide rubric must pack fewer cases per call. This
    /// is the ceiling that was missing when a 3-dimension rubric on a verbose judge lost an entire
    /// batch to a truncated response.
    #[test]
    fn the_response_budget_shrinks_the_batch_as_the_rubric_widens() {
        let narrow = cases_per_response(&rubric_with(1), 16_000);
        let wide = cases_per_response(&rubric_with(8), 16_000);
        assert!(
            narrow > wide,
            "a wider rubric must pack fewer cases ({narrow} vs {wide})"
        );
        assert!(wide >= 1, "the ceiling must never reach zero cases");
    }

    /// The packer must never plan a batch whose projected response (`cases x dims x per-dim
    /// tokens`) exceeds the ceiling the request carries. Arm A (no wire clamp) over-packs at the
    /// default-effort wire ceiling: 1/2/3/6 dims pack 72/36/24/12 against 18/9/6/3 that fit.
    #[test]
    fn no_batch_is_planned_past_the_wire_ceiling() {
        for wire in [4096u64, 64_000] {
            for dims in [1usize, 2, 3, 6] {
                let packed = cases_per_response(
                    &rubric_with(dims),
                    response_budget(DEFAULT_MAX_OUT_TOKENS, Some(wire)),
                );
                let projected = (packed * dims * OUT_TOKENS_PER_DIM) as u64;
                assert!(
                    projected <= wire,
                    "{dims} dim(s): {packed} case(s) project {projected} tokens against a {wire} ceiling"
                );
            }
        }
    }

    /// The floor: where the wire already carries more than the budget (`xhigh`/`max`, 64k), and where
    /// the path sends no ceiling at all, the batch sizes are exactly what they were.
    #[test]
    fn the_clamp_does_not_shrink_batches_the_wire_already_fits() {
        for wire in [Some(64_000u64), None] {
            for (dims, was) in [(1usize, 72usize), (2, 36), (3, 24), (6, 12)] {
                let now = cases_per_response(
                    &rubric_with(dims),
                    response_budget(DEFAULT_MAX_OUT_TOKENS, wire),
                );
                assert_eq!(now, was, "{dims} dim(s) at wire {wire:?}");
            }
        }
    }

    /// A rubric the model is never asked about cannot overrun its response.
    #[test]
    fn an_all_deterministic_rubric_has_no_response_ceiling() {
        let r: Rubric = serde_json::from_value(serde_json::json!({
            "name": "det", "threshold": 0.5,
            "dimensions": [{ "key": "e", "description": "d", "weight": 1.0,
                             "kind": "contains", "check": { "expect": "x" } }]
        }))
        .unwrap();
        assert_eq!(cases_per_response(&r, 16_000), usize::MAX);
    }

    #[test]
    fn packs_up_to_the_case_limit() {
        let cases: Vec<BenchmarkCase> = (0..7).map(|_| case(Some("a"), 1)).collect();
        let groups = plan(&cases, 3, 1_000_000);
        assert_eq!(groups.len(), 3);
        assert_eq!(groups[0], vec![0, 1, 2]);
        assert_eq!(groups[2], vec![6]);
    }

    #[test]
    fn cases_without_output_are_never_batched() {
        let cases = vec![case(Some("a"), 1), case(None, 1), case(Some("a"), 1)];
        let groups = plan(&cases, 10, 1_000_000);
        assert_eq!(
            groups,
            vec![vec![0, 2]],
            "an unjudgeable case must not take up a slot or shift indices"
        );
    }

    #[test]
    fn the_size_budget_splits_a_batch_the_count_would_have_allowed() {
        let cases: Vec<BenchmarkCase> = (0..4).map(|_| case(Some("a"), 100)).collect();
        let groups = plan(&cases, 10, 250);
        assert_eq!(
            groups.len(),
            2,
            "10 cases fit by count but only 2 fit the budget: {groups:?}"
        );
    }

    #[test]
    fn an_oversized_case_is_judged_alone_not_dropped() {
        let cases = vec![
            case(Some("a"), 10),
            case(Some("a"), 10_000),
            case(Some("a"), 10),
        ];
        let groups = plan(&cases, 10, 100);
        let flat: Vec<usize> = groups.iter().flatten().copied().collect();
        assert_eq!(flat, vec![0, 1, 2], "every judgeable case must be planned");
        assert!(
            groups.iter().any(|g| g == &vec![1]),
            "the oversized case gets its own call: {groups:?}"
        );
    }
}
