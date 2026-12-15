use lighttrack_core::{CASES_RUN_KEY, PARTIAL_REASON_CASES, PARTIAL_REASON_KEY};
use serde_json::{json, Value};

use super::claim::best_claim;
use super::matrix::MatrixAcc;
use super::params::RunCtx;
use crate::stats::{
    annotate_discrimination, annotate_effort_curve, annotate_frontier, FrontierInput, FrontierRow,
    LadderRow,
};
use crate::util::{aggregate_status, join_csv};

/// The cross-target half of the run: the honest headline status, the printed run-level warnings,
/// and the matrix summary with its frontier, tier-discrimination and effort-curve annotations.
/// Returned rather than printed so a test can read what an operator would have been shown.
pub(super) fn build_summary(cx: &RunCtx, mx: &MatrixAcc) -> (String, Value) {
    let cli = cx.p.cli;
    let (bench, cancelled, budget, case_tiers, ng) =
        (cx.p.bench, cx.cancelled, &cx.budget, &cx.case_tiers, cx.ng);
    // One honest headline status for the whole comparison: regressed if any target regressed.
    let overall = aggregate_status(&mx.statuses.iter().map(String::as_str).collect::<Vec<_>>());
    if cancelled {
        println!(
            "\nCANCELLED RUN: an operator stopped this comparison at a case boundary. The table \
             below is partial — it is not a finished comparison."
        );
    }
    if budget.halted() {
        println!(
            "\nPARTIAL RUN: the ${:.4} spend reached --max-cost ${:.2}; some cases were never run. \
             Treat the table below as a partial comparison, not a finished one.",
            budget.spent_usd(),
            budget.limit_usd().unwrap_or(cli.max_cost),
        );
    }
    // Seat calls are reported at list price beside the money, never inside it: the two answer
    // "what did this cost us" and "what would it have cost on a key", and only the first is spend.
    let seat_usd = budget.seat_usd();
    if seat_usd > 0.0 {
        println!(
            "\nspend ${:.4} (held to --max-cost) · seat (list price) ${seat_usd:.4} (subscription \
             seat calls: reported, not charged)",
            budget.spent_usd(),
        );
    }
    if !mx.all_price_warnings.is_empty() {
        println!(
            "\nwarning: no price book entry for {} — every $ figure below is a LOWER bound",
            join_csv(&mx.all_price_warnings)
        );
    }
    if bench.baseline_score.is_some() {
        println!(
            "\ncompare verdict vs baseline {:.3}: {overall}",
            bench.baseline_score.unwrap_or(0.0)
        );
    }

    // Render the leaderboard via the shared render layer, so the runner, CLI, and MCP agree.
    let target_rows: Vec<Value> = mx
        .rows
        .iter()
        .map(|r| {
            let mut row = json!({
                "label": r.label, "mean": r.mean, "pass_rate": r.pass_rate,
                "agreement": r.agreement, "gen_cost_usd": r.gen_cost,
                "judge_cost_usd": r.judge_cost, "p50_latency_ms": r.p50.unwrap_or(0),
                "errored": r.errored,
            });
            // Only when the target declared one: a run of targets with no effort axis keeps the
            // exact row shape it had, and an absent key means "the provider's default", which is a
            // different fact from any named level.
            if let Some(e) = r.effort {
                row["effort"] = json!(e.as_str());
            }
            // Only where a seat stopped a target, so every other row keeps its shape.
            if r.not_run > 0 {
                row["not_run"] = json!(r.not_run);
            }
            row
        })
        .collect();
    // Hoisted out of the `json!` below so the subset fact can also be *printed*: the render layer's
    // winner line has no slot for a caveat on a claim it calls significant, and an operator whose
    // `best` rests on four of twelve cases must not have to open the JSON to find that out.
    let best = best_claim(&mx.per_target);
    if let Some(caveats) = best.get("caveats").and_then(Value::as_array) {
        for c in caveats.iter().filter_map(Value::as_str) {
            println!("\nBEST CLAIM — {c}.");
        }
    }
    if let Some(note) = best
        .get("note")
        .and_then(Value::as_str)
        .filter(|n| n.contains("cannot be tested"))
    {
        println!("\nBEST CLAIM — {note}.");
    }
    let mut summary = json!({
        "n_cases": cx.p.cases.len(), "targets": target_rows, "status": overall,
        "best": best,
        // Run-level spend facts, beside the leaderboard rather than buried per target.
        "budget_halted": budget.halted(),
        "cancelled": cancelled,
        // Paid dollars only (D35); `seat_usd` is the seat calls' list price, always written, and
        // `seat_list_usd` below is the same figure under main's v0.0.11 key, written when non-zero.
        "spend_usd": budget.spent_usd(),
        "seat_usd": seat_usd,
        "budget_limit_usd": budget.limit_usd(),
        // Unpriced models make every $ figure above a LOWER bound. This is the aggregate view of
        // the per-target `price_warnings` arrays, which no reader of the table ever opened.
        "price_warnings": mx.all_price_warnings.iter().cloned().collect::<Vec<_>>(),
    });
    // Only when a seat ran something, so a metered-only run keeps the exact shape it had.
    if seat_usd > 0.0 {
        summary["seat_list_usd"] = json!(seat_usd);
    }
    // The cost–quality surface and the cheapest-sufficient recommendation, beside `best`. This is
    // the ONLY place either lives: compare mode posts one run report per target from inside the
    // per-target loop above, as each target finishes, so a crash mid-matrix still records the
    // targets that completed — and the frontier is only knowable once every target is done. Stamping
    // it on those reports would mean deferring the posts, trading a real durability property for a
    // reporting nicety. See BENCHMARK_FRAMEWORK §2b.
    // A targeted re-run says so on the matrix too, not only on each target's run.
    if let Some(ran) = cx.p.report_extra.and_then(|e| e.get(CASES_RUN_KEY)) {
        summary[CASES_RUN_KEY] = ran.clone();
        summary[PARTIAL_REASON_KEY] = json!(PARTIAL_REASON_CASES);
    }
    annotate_frontier(
        &mut summary,
        &FrontierInput {
            // Zipped by position, not matched by label: two targets may legitimately carry the same
            // display label, and both vectors are pushed once per target in target order.
            rows: &mx
                .rows
                .iter()
                .zip(&mx.per_target)
                .map(|(r, (_, _, scores))| FrontierRow {
                    label: r.label.clone(),
                    mean: r.mean,
                    gen_cost_usd: r.gen_cost,
                    judged_cases: r.judged,
                    gen_unpriced: r.gen_unpriced,
                    p50_ms: r.p50,
                    p95_ms: r.p95,
                    scores: scores.clone(),
                })
                .collect::<Vec<_>>(),
            partial: cancelled || budget.halted() || mx.any_skipped,
            partial_reason: if cancelled {
                "cancelled by an operator"
            } else if budget.halted() {
                "halted at its spend ceiling"
            } else if crate::case_subset::CaseSubset::from_extra(cx.p.report_extra).is_targeted() {
                "a targeted re-run over chosen cases"
            } else {
                "left with cases it never ran"
            },
        },
    );
    // Which tiers of the corpus actually did any work, across targets. Printed rather than persisted,
    // for the same reason the frontier is: it is inherently cross-target, and the per-target run
    // reports are posted from inside the loop above so a crash mid-matrix still records what
    // finished. Descriptive — it reports the spread of the per-tier means and says whether they
    // differed; it does not test anything, and there is deliberately no per-tier recommendation.
    annotate_discrimination(
        &mut summary,
        &mx.per_target
            .iter()
            .map(|(label, _, scores)| (label.as_str(), scores.as_slice()))
            .collect::<Vec<_>>(),
        case_tiers,
    );
    // What a higher rung bought over the one below it: whether the dial moved the thinking at all,
    // which cases flipped, and what the extra thinking cost. Printed beside the discrimination
    // verdict and, like it, descriptive — see `stats::effort_curve`.
    annotate_effort_curve(
        &mut summary,
        &mx.ladder
            .iter()
            .map(|(label, key, model, effort, cases)| LadderRow {
                label,
                key: key.clone(),
                model: model.clone(),
                effort: *effort,
                cases,
            })
            .collect::<Vec<_>>(),
        case_tiers,
        ng,
    );

    (overall.to_string(), summary)
}
