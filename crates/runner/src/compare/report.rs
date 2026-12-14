use serde_json::{json, Map, Value};

use lighttrack_core::{family_of, BenchTarget, ProviderFamily};

use super::acc::TargetAcc;
use super::claim::r3;
use super::finish::Verdict;
use super::health::Latch;
use super::matrix::MatrixAcc;
use super::params::RunCtx;
use crate::http::post;
use crate::stats::{
    annotate_significance, annotate_thinking_tiers, annotate_tiers, annotate_verdict,
};
use crate::targets::ResolvedTarget;
use crate::util::{add_price_warnings, now_ts, stamp_determinism};

impl TargetAcc {
    /// Build this target's run report and post it. Posted per target, as each finishes, so a crash
    /// mid-matrix still records the targets that completed.
    pub(super) fn post_run(
        &mut self,
        cx: &RunCtx,
        rt: &ResolvedTarget,
        label: &str,
        run_id: &str,
        v: Verdict,
        mx: &mut MatrixAcc,
    ) -> anyhow::Result<()> {
        let (cli, http, bench) = (cx.p.cli, cx.p.http, cx.p.bench);
        let (cancelled, n_c, ng, samples) = (cx.cancelled, cx.n_c, cx.ng, cx.p.samples);
        let (budget, case_tiers, endpoint_identity) =
            (&cx.budget, &cx.case_tiers, &cx.endpoint_identity);
        let t: &BenchTarget = &rt.target;
        let Verdict {
            mean,
            pass_rate,
            mean_agree,
            p50,
            p95,
            summary,
            sig,
            status,
        } = v;
        let scalar_fallback = sig.scalar_fallback;
        let report_extra = cx.p.report_extra;
        let dim_means: Map<String, Value> = self
            .dim_sums
            .iter()
            .map(|(k, s)| (k.clone(), json!(r3(s / self.judged.max(1) as f64))))
            .collect();
        let mut report = json!({
            "mode": "compare", "target": label, "provider": t.provider, "model": t.model,
            // The level this target actually generated at, from the declared field or an `@effort`
            // suffix — `null` where the provider's default applied. A promotion gate reading this
            // report must be able to tell which of the two it certified.
            "effort": t.resolved_effort().map(|e| e.as_str()),
            "prompt_label": t.label, "gen_cost_usd": self.gen_cost, "judge_cost_usd": self.judge_cost,
            "target_kind": t.kind.as_str(),
            "target_resolved_prompt_version": rt.resolved_version,
            "gen_tokens": self.gen_tokens, "judge_tokens": self.judge_tokens,
            "errored_cases": self.errored, "gen_samples": ng, "judge_samples": samples,
            "score_post_failures": self.score_post_failures,
            "injection_suspected_cases": self.injected,
            "self_preference": self.self_preference,
            "agreement": r3(mean_agree), "dimensions": Value::Object(dim_means),
            "verdict": status, "baseline": bench.baseline_score,
            // Spend control, recorded on the run so "why does this only have 40 cases?" is
            // answerable from the run alone.
            "partial": self.skipped > 0,
            "cancelled": cancelled,
            "budget_halted": self.skipped
                > self.filtered + self.latched_skips + self.unselected + self.seat_stops
                && !cancelled,
            "skipped_cases": self.skipped,
            // Rendered as distinctly as `partial` and `budget_halted`: a missing row because the
            // provider was down must not read like a missing row because the money ran out.
            "health_filtered_cases": self.filtered,
            // A refused configuration or a spent seat is reported as itself, never folded into the
            // health filter: the first is a fact about the target, the second about its allowance.
            "latched_cases": self.latched_skips,
            // A targeted re-run's own count: cases nobody asked this run for (track residue).
            "unselected_cases": self.unselected,
            // Cells a spent seat kept from running: the call that met the limit and those never
            // started after it. Not failures — absent from `errored_cases`, from the scores and
            // from every pairing (track residue).
            "not_run": self.not_run,
            "breaker_overrides": self.overrides,
            "cases_planned": n_c,
            "budget_limit_usd": budget.limit_usd(),
            "budget_spent_usd": budget.spent_usd(),
            // List price of the calls a subscription seat answered: reported, never billed, and
            // never part of the figure above.
            "budget_seat_usd": budget.seat_usd(),
            "estimated_cost_usd": cx.estimate_usd,
        });
        // What this target's generations spent in tokens, and which count stands for its thinking:
        // `reasoning_tokens` only where every call reported the split, `output_tokens` otherwise.
        let (out_tokens, reasoning_tokens, thinking_basis) = self.target_spend.totals();
        // The target's own service bar, and how the run fared against it. Only when one was set, so
        // every existing report keeps the exact shape it had.
        if let Some(l) = &t.limits {
            report["limits"] = json!(l);
            report["limit_breach_cases"] = json!(self.limit_breach_cases);
            report["limits_unchecked_cases"] = json!(self.limits_unchecked_cases);
        }
        // What an agent target is: its identity and the digest of the config files behind it.
        if let Some(agent) = self.agent.take() {
            report["agent"] = agent;
        }
        match &self.latch {
            Some(Latch::Refused { kind, detail }) => {
                report["refused"] = json!({ "kind": kind.as_str(), "detail": detail });
            }
            Some(Latch::Exhausted { wait, detail }) => {
                report["exhausted"] =
                    json!({ "wait_secs": wait.map(|w| w.as_secs()), "detail": detail });
            }
            None => {}
        }
        report["gen_output_tokens"] = json!(out_tokens);
        report["reasoning_tokens"] = json!(reasoning_tokens);
        report["thinking_basis"] = json!(thinking_basis.map(|b| b.as_str()));
        // Stamped only on the rows that actually went through the probed endpoint: a matrix that
        // compares a local runtime against Anthropic must not label the Anthropic row with the
        // local endpoint's identity. Absent key = operator-asserted, which is what every row
        // carried before this existed.
        if t.kind.is_model() && family_of(&t.provider) == ProviderFamily::OpenAi {
            if let Some(id) = &endpoint_identity {
                report["endpoint_identity"] = json!(id);
            }
        }
        // The headline `determinism` is the weaker of generation and judging, with both halves
        // recorded beside it — a run whose candidates were resampled must not read as exact.
        stamp_determinism(
            &mut report,
            self.target_gen_determinism,
            self.target_determinism,
        );
        // `cases` was unbounded — a big dataset wrote a report blob that grew with it. It is now a
        // bounded preview carrying its own truncation signal; the complete per-case record is the
        // run's scores (`GET /v1/scores?run=<id>`).
        let mut case_reports = std::mem::take(&mut self.case_reports);
        crate::bench::stamp_case_ids(&mut case_reports, cx.p.cases);
        crate::bench::attach_cases(&mut report, "cases", case_reports);
        annotate_significance(&mut report, &summary, scalar_fallback);
        annotate_verdict(&mut report, &sig);
        // Per-tier means and counts go on the PERSISTED run report, so a CI gate, `get_benchmark_runs`
        // and MCP can all read later which part of the corpus this target was actually measured on.
        // The cross-target verdict cannot live here — it is not a fact about one target — and is
        // annotated onto the printed matrix summary below.
        annotate_tiers(&mut report, &self.case_scores, case_tiers);
        // Where this target found work to do, in its own tokens rather than in the operator's
        // grades — persisted beside the per-tier means for the same readers.
        annotate_thinking_tiers(&mut report, &self.case_spends, case_tiers, thinking_basis);
        // This target's rung of the ladder, if it declared one.
        if let (true, Some(effort)) = (t.kind.is_model(), t.resolved_effort()) {
            let prompt = rt
                .content
                .as_deref()
                .or(t.system_prompt.as_deref())
                .unwrap_or("");
            mx.ladder.push((
                label.to_string(),
                format!("{}/{}|{prompt}", t.provider, t.bare_model()),
                format!("{}/{}", t.provider, t.bare_model()),
                effort,
                std::mem::take(&mut self.case_spends),
            ));
        }
        add_price_warnings(&mut report, &self.price_warnings);
        crate::bench::stamp_pins(&mut report, bench, report_extra);
        let run = json!({
            "id": run_id,
            "benchmark_id": bench.id, "n_cases": self.judged, "mean_score": mean, "pass_rate": pass_rate,
            "cost_usd": self.gen_cost + self.judge_cost, "status": status, "finished_at": now_ts(),
            "p50_latency_ms": p50, "p95_latency_ms": p95, "total_tokens": self.gen_tokens + self.judge_tokens,
            "report": report,
        });
        post(cli, http, "/v1/benchmark-runs", &run)?;
        Ok(())
    }
}
