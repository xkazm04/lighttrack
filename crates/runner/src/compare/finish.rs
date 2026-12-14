use lighttrack_core::BenchTarget;

use super::acc::TargetAcc;
use super::claim::halt_status;
use super::health::{Latch, OPEN_AFTER_FAILURES};
use super::matrix::MatrixAcc;
use super::params::RunCtx;
use super::row::LeaderboardRow;
use crate::history::{instrument_caveat, previous_case_scores, Comparable, Instrument};
use crate::stats::paired::SigVerdict;
use crate::stats::{paired_deltas_by_case, values, verdict, PairedEvidence, Summary};
use crate::targets::ResolvedTarget;
use crate::util::{join_csv, percentiles};

/// What one target's finished fold decided: the aggregates and the significance verdict, which the
/// run report is then built from.
pub(super) struct Verdict {
    pub(super) mean: f64,
    pub(super) pass_rate: f64,
    pub(super) mean_agree: f64,
    pub(super) p50: Option<u64>,
    pub(super) p95: Option<u64>,
    pub(super) summary: Summary,
    pub(super) sig: SigVerdict,
    pub(super) status: &'static str,
}

impl TargetAcc {
    /// Close the target: its leaderboard row, its verdict against baseline and history, and the
    /// printed health/budget/pairing lines.
    pub(super) fn finish(
        &mut self,
        cx: &RunCtx,
        rt: &ResolvedTarget,
        label: &str,
        mx: &mut MatrixAcc,
    ) -> Verdict {
        let (cli, bench) = (cx.p.cli, cx.p.bench);
        let (cancelled, n_c, m, dsv, budget) = (cx.cancelled, cx.n_c, cx.m, cx.dsv, &cx.budget);
        let history = &cx.history;
        let t: &BenchTarget = &rt.target;
        let (filtered, overrides) = (self.filtered, self.overrides);
        let mean = if self.judged > 0 {
            self.overall_sum / self.judged as f64
        } else {
            0.0
        };
        let pass_rate = if self.judged > 0 {
            self.passes as f64 / self.judged as f64
        } else {
            0.0
        };
        let mean_agree = if self.judged > 0 {
            self.agree_sum / self.judged as f64
        } else {
            1.0
        };
        let (p50, p95) = percentiles(&mut self.latencies);
        mx.rows.push(LeaderboardRow {
            label: label.to_string(),
            effort: t.resolved_effort(),
            mean,
            pass_rate,
            gen_cost: self.gen_cost,
            judge_cost: self.judge_cost,
            p50,
            p95,
            errored: self.errored,
            not_run: self.not_run,
            agreement: mean_agree,
            judged: self.judged,
            gen_unpriced: self.gen_unpriced,
        });

        // Per-target verdict vs the benchmark baseline: the absolute-floor CI test (now at the
        // family-wise-corrected critical z) composed with a paired per-case test against this
        // target's previous comparable run. Either firing means `regressed`, so the correction can
        // only trade a false alarm for a real detection — never disarm the gate.
        let summary = Summary::of(&values(&self.case_scores));
        let rubric_id = crate::bench::pinned_rubric_id(bench);
        let instrument = Instrument::new(&bench.judge_model, Some(&rubric_id));
        let comparable = Comparable {
            target: label,
            current: &self.case_scores,
            dsv,
            instrument: &instrument,
        };
        let prev = previous_case_scores(history, &comparable);
        // Aligned on the case id and intersected, never zipped by position: the baseline is another
        // run's compacted vector, and "same length" was never evidence that it described the same
        // cases. What comes back carries how many cases the test actually ran over.
        let pairing = prev
            .as_ref()
            .map(|p| paired_deltas_by_case(&self.case_scores, &p.scores));
        let evidence = pairing
            .as_ref()
            .and_then(|r| r.as_ref().ok())
            .map(|pairing| PairedEvidence {
                pairing,
                preview_limited: prev.as_ref().is_some_and(|p| p.preview_limited),
            });
        let mut sig = verdict(
            if self.judged > 0 {
                bench.baseline_score
            } else {
                None
            },
            &summary,
            evidence.as_ref(),
            m,
        );
        // A baseline that WAS found and then could not be paired is a different fact from no
        // baseline at all, and the generic "no comparable previous run" caveat would report the
        // second when the first happened. Say which refusal it was.
        if let Some(Err(e)) = &pairing {
            sig.caveats.push(format!(
                "a previous comparable run was found but could not be paired with this one — {}",
                e.reason()
            ));
        }
        // The newest run of this target was scored by another judge or rubric and was passed over.
        if let Some(c) = instrument_caveat(history, &comparable) {
            println!("  {c}");
            sig.caveats.push(c);
        }
        // A budget-halted target judged only part of its cases, so its mean is a mean over whatever
        // the money reached — it must never be published under a verdict vocabulary that reads as a
        // completed run. `partial` is that honest status (the `--gate` contract treats it as
        // unverified, like `no_baseline`).
        let status = halt_status(cancelled, self.skipped, self.errored, sig.status);
        // Track residue (M32): a spec with cases this server could not resolve did not run whole.
        let status = if crate::spec::holds_partial(cx.p.report_extra, status) {
            "partial"
        } else {
            status
        };
        match &self.latch {
            Some(Latch::Refused { kind, detail }) => println!(
                "  REFUSED ({}): this target's configuration cannot run — {detail}. {} of {n_c}                  case(s) were not attempted after the first refusal. This says nothing about the                  provider's health and no breaker was involved; fix or drop the target and re-run.",
                kind.as_str(),
                self.latched_skips,
            ),
            Some(Latch::Exhausted { wait, detail }) => println!(
                "  EXHAUSTED: this target's seat is spent — {detail}. NOT RUN: {} of {n_c} case(s) \
                 — each call that met the limit and every case not started by then. They are not \
                 failures: no score was written for them and they are in no paired test. \
                 Provider-stated wait: {}. This row is PARTIAL because the allowance ran out, not \
                 because the provider was down or the target scored badly; re-run once it resets.",
                self.not_run,
                wait.map_or_else(
                    || "none stated".to_string(),
                    |w| format!("{}s", w.as_secs())
                ),
            ),
            None => {}
        }
        if self.filtered > 0 {
            println!(
                "  HEALTH FILTER: {filtered} of {n_c} case(s) were never run — this target failed \
                 {OPEN_AFTER_FAILURES} consecutive generations, so its breaker opened. This row is \
                 PARTIAL because the provider was unavailable, which is itself a measurement — not \
                 because it scored badly."
            );
        }
        if self.overrides > 0 {
            println!(
                "  BREAKER OVERRIDE: {overrides} case(s) were attempted with EVERY target's breaker \
                 open. The empty-set rule fired: refusing to route when everything looks sick turns \
                 a partial outage into a total one, and only allowed traffic can ever close a breaker."
            );
        }
        // Budget/cancel skips are what the two lines below are about; a health-filtered cell has
        // already reported it
        let halted =
            self.skipped - self.filtered - self.latched_skips - self.unselected - self.seat_stops;
        if halted > 0 && cancelled {
            println!(
                "  CANCELLED: {halted} of {n_c} case(s) were never run — an operator stopped this \
                 run. Results below are PARTIAL."
            );
        } else if halted > 0 {
            println!(
                "  BUDGET HALT: {halted} of {n_c} case(s) were never run — the run's ${:.4} spend \
                 reached --max-cost ${:.2}. Results below are PARTIAL.",
                budget.spent_usd(),
                budget.limit_usd().unwrap_or(cli.max_cost),
            );
        }
        if let (Some(d), Some(p)) = (sig.mean_delta, sig.p_value) {
            // `n` here is the PAIRED n — the cases both runs judged — not `summary.n`, this run's
            // own case count. The two are the same number only when neither run lost a case, and
            // printing the larger one beside a paired p overstates exactly the evidence the p rests
            // on. Anything dropped is named on the next line rather than left as a smaller number.
            println!(
                "  vs previous run (paired, n={}): mean Δ={d:+.3}, p={p:.4} (α={:.4} after {} \
                 -target correction)",
                sig.paired_cases.unwrap_or(summary.n),
                sig.alpha,
                m
            );
            if sig.paired_dropped.unwrap_or(0) > 0 {
                println!(
                    "    SUBSET PAIRING: {} case(s) were self.judged by only one of the two runs and \
                     are not in this test. The delta holds for the cases that remain.",
                    sig.paired_dropped.unwrap_or(0)
                );
            }
            if prev.as_ref().is_some_and(|p| p.preview_limited) {
                println!(
                    "    PREVIEW-LIMITED BASELINE: the previous run's report logged only the first \
                     of its cases, so this pairing covers that prefix — the same cases in both \
                     runs, but a systematic subset rather than a random one."
                );
            }
        }
        mx.statuses.push(status.to_string());
        mx.any_skipped |= self.skipped > 0;
        mx.per_target
            .push((label.to_string(), mean, self.case_scores.clone()));
        if !self.price_warnings.is_empty() {
            println!(
                "  warning: no price book entry for {} — cost undercounted",
                join_csv(&self.price_warnings)
            );
        }
        mx.all_price_warnings
            .extend(self.price_warnings.iter().cloned());

        Verdict {
            mean,
            pass_rate,
            mean_agree,
            p50,
            p95,
            summary,
            sig,
            status,
        }
    }
}
