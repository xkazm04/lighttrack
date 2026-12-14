use std::collections::{BTreeSet, HashMap};

use serde_json::{json, Map, Value};

use lighttrack_core::{BenchTarget, ScoreKind};
use lighttrack_engine::Determinism;

use super::cell::Cell;
use super::claim::r3;
use super::health::Latch;
use super::params::RunCtx;
use crate::case_spend::GenSpend;
use crate::http::post;
use crate::provenance::{merge_details, weakest_reasoning};
use crate::stats::{stability, CaseScore, CaseSpend};
use crate::targets::ResolvedTarget;

/// One target's running totals, folded cell by cell in case order so the leaderboard row, the
/// posted scores and the printed log are byte-identical at any `--jobs`.
#[derive(Default)]
pub(super) struct TargetAcc {
    pub(super) overall_sum: f64,
    pub(super) passes: u32,
    pub(super) judged: u32,
    pub(super) gen_cost: f64,
    pub(super) judge_cost: f64,
    pub(super) errored: u32,
    pub(super) latencies: Vec<u64>,
    pub(super) dim_sums: HashMap<String, f64>,
    pub(super) agree_sum: f64,
    pub(super) case_reports: Vec<Value>,
    pub(super) gen_tokens: u64,
    pub(super) judge_tokens: u64,
    pub(super) price_warnings: BTreeSet<String>,
    pub(super) gen_unpriced: bool,
    pub(super) target_spend: GenSpend,
    /// Carries the case index, not just a position in this vector: errored cells are skipped, so
    /// index `k` here is the k-th *judged* case and says nothing about which case it was.
    pub(super) case_scores: Vec<CaseScore>,
    /// What each judged case's generation spent — the per-case half of the thinking measures.
    pub(super) case_spends: Vec<CaseSpend>,
    /// Verdicts the API refused/couldn't take, and cases whose content imitated a judge-prompt
    /// boundary. Both land in the run report instead of scrolling past on stderr.
    pub(super) score_post_failures: u32,
    pub(super) injected: u32,
    /// Cases this target's own service limits failed, and cases where a limit was set but had
    /// nothing to compare against. The second is never folded into "passed".
    pub(super) limit_breach_cases: u32,
    pub(super) limits_unchecked_cases: u32,
    /// Weakest determinism stamp across judged / generated cells. `None` until something ran — a
    /// target with no verdicts claims nothing. Tracked separately: a pinned judge over a redrawn
    /// candidate is not a reproducible run.
    pub(super) target_determinism: Option<Determinism>,
    pub(super) target_gen_determinism: Option<Determinism>,
    pub(super) skipped: u32,
    /// Health-filtered cells, counted apart from budget/cancel skips, and cells attempted over an
    /// open breaker under the empty-set rule.
    pub(super) filtered: u32,
    pub(super) overrides: u32,
    pub(super) self_preference: bool,
    /// Why this target stopped being dispatched when it was a refusal or a spent seat rather than ill
    /// health, and how many cells that cost it. Reported apart from the health filter.
    pub(super) latch: Option<Latch>,
    pub(super) latched_skips: u32,
    /// Cells a targeted re-run (`--cases`) did not ask for. Counted in `skipped`, reported apart.
    pub(super) unselected: u32,
    /// Cells a spent seat kept from running (track residue): the call that met the limit and every
    /// cell skipped after it. Counted in `skipped`, never in `errored` — nothing was measured, so
    /// nothing failed. `seat_stops` is the part of it that is not already in `latched_skips`.
    pub(super) not_run: u32,
    pub(super) seat_stops: u32,
    /// An agent target's `agent` report block: its identity and the config digest behind it.
    pub(super) agent: Option<Value>,
}

impl TargetAcc {
    /// Fold one cell (case index `i`, zero-based) into the totals, printing and posting its verdict.
    pub(super) fn fold_cell(
        &mut self,
        cx: &RunCtx,
        rt: &ResolvedTarget,
        label: &str,
        run_id: &str,
        i: usize,
        cell: Cell,
    ) {
        let (cli, http, bench) = (cx.p.cli, cx.p.http, cx.p.bench);
        let (jp, jm, ng) = (&cx.jp, &cx.jm, cx.ng);
        let t: &BenchTarget = &rt.target;
        if cell.unselected {
            self.unselected += 1;
            self.skipped += 1;
            return;
        }
        if cell.breaker_override {
            self.overrides += 1;
        }
        let seat_spent = matches!(cell.latch, Some(Latch::Exhausted { .. }));
        if cell.latched_skip {
            self.latched_skips += 1;
            self.skipped += 1;
            self.not_run += u32::from(seat_spent);
            if self.latch.is_none() {
                self.latch = cell.latch;
            }
            return;
        }
        if let Some(l) = &cell.latch {
            self.latch.get_or_insert_with(|| l.clone());
        }
        if cell.filtered {
            self.filtered += 1;
            self.skipped += 1;
            return;
        }
        if cell.skipped {
            self.skipped += 1;
            return;
        }
        // The seat ran out on this call: a fact about the allowance, not about the target.
        let stopped = seat_spent && cell.cand_scores.is_empty();
        if let Some(msg) = &cell.error_msg {
            let what = if stopped { "NOT RUN, not failed: " } else { "" };
            println!("  case {}: {what}{msg}", i + 1);
        }
        self.price_warnings.extend(cell.price_warnings);
        self.gen_unpriced |= cell.gen_unpriced;
        if let Some(g) = cell.gen_determinism {
            self.target_gen_determinism = Some(
                self.target_gen_determinism
                    .map_or(g, |prev| prev.weakest(g)),
            );
        }
        // Costs/latency/tokens accrue even for an errored (no-candidate) case — the calls still
        // burned tokens and $ before the sampling loop broke.
        self.gen_cost += cell.gen_cost;
        self.gen_tokens += cell.gen_tokens;
        self.judge_cost += cell.judge_cost;
        self.judge_tokens += cell.judge_tokens;
        self.latencies.extend(cell.latencies);
        self.target_spend.absorb(&cell.spend);
        if stopped {
            // Not run, not failed, and no score is written for it.
            self.not_run += 1;
            self.seat_stops += 1;
            self.skipped += 1;
            return;
        }
        if cell.cand_scores.is_empty() {
            self.errored += 1;
            return;
        }

        let n = cell.cand_scores.len() as f64;
        let case_score = cell.cand_scores.iter().sum::<f64>() / n;
        // A case passes when the majority of its candidates did.
        let mut case_pass = (cell.cand_passes as f64 / n) >= 0.5;
        // The rubric has had its say; now this target's service limits do. A case that answered
        // well but cost or took more than the configuration is allowed to is a failure of the
        // configuration — and the *score* is deliberately left alone, so quality in every report
        // that reads it stays readable as quality.
        let mut facts = cell.spend.facts();
        if let (Some(limits), Some(f)) = (t.limits.as_ref(), facts.as_mut()) {
            let check = limits.check(f.cost_usd, f.latency_ms);
            if !check.passed() {
                case_pass = false;
                self.limit_breach_cases += 1;
                println!(
                    "  case {}: LIMIT BREACH ({}) — scored {:.2} and still fails: this is the \
                     configuration being unaffordable, not the answer being wrong",
                    i + 1,
                    check.breached.join(", "),
                    case_score,
                );
            }
            if !check.unchecked.is_empty() {
                self.limits_unchecked_cases += 1;
                eprintln!(
                    "  case {}: limit(s) {} NOT CHECKED — nothing to compare against (an \
                     unpriced model reports no cost; a target may report no latency). The case \
                     was not admitted by the limit, it was never tested by it",
                    i + 1,
                    check.unchecked.join(", "),
                );
            }
            f.limit_breaches = check.breached.iter().map(|s| s.to_string()).collect();
            f.limits_unchecked = check.unchecked.iter().map(|s| s.to_string()).collect();
        }
        let gen_agree = stability(&cell.cand_scores);
        let judge_agree = cell.judge_agrees.iter().sum::<f64>() / n;
        // Headline agreement: generation stability when sampling, else the judge's own agreement.
        let case_agree = if ng > 1 { gen_agree } else { judge_agree };

        self.overall_sum += case_score;
        self.case_scores
            .push(CaseScore::new(i as u32 + 1, case_score));
        self.agree_sum += case_agree;
        if case_pass {
            self.passes += 1;
        }
        self.judged += 1;

        let mut dims_obj = Map::new();
        for (k, s) in &cell.case_dim_sums {
            let dm = s / n;
            *self.dim_sums.entry(k.clone()).or_insert(0.0) += dm;
            dims_obj.insert(k.clone(), json!(r3(dm)));
        }
        let dim_str: String = dims_obj
            .iter()
            .map(|(k, v)| {
                format!(
                    "{k}={}",
                    v.as_f64().map(|x| format!("{x:.2}")).unwrap_or_default()
                )
            })
            .collect::<Vec<_>>()
            .join(" ");
        self.case_spends.push(CaseSpend {
            case: i as u32 + 1,
            score: case_score,
            pass: case_pass,
            output_tokens: facts.as_ref().and_then(|f| f.output_tokens),
            reasoning_tokens: facts.as_ref().and_then(|f| f.reasoning_tokens),
            cost_usd: facts.as_ref().and_then(|f| f.cost_usd),
        });
        let mut entry = json!({
            "case": i + 1, "score": r3(case_score), "pass": case_pass,
            "gen_agreement": r3(gen_agree), "judge_agreement": r3(judge_agree),
            "n_candidates": cell.cand_scores.len(), "dimensions": Value::Object(dims_obj),
            "generation": facts,
        });
        // Tool-call cases: which tools were expected and called, for the gate report's `tools` block.
        let expected = cx.p.cases.get(i).and_then(|c| c.expected.as_deref());
        if let Some(t) = crate::report::tools::case_facts(expected, cell.answer.as_deref()) {
            entry["tool"] = t;
        }
        self.case_reports.push(entry);
        println!(
            "  case {}: score={:.2} pass={} gen_agree={:.2} judge_agree={:.2} (n_gen={})  {dim_str}",
            i + 1,
            case_score,
            case_pass,
            gen_agree,
            judge_agree,
            cell.cand_scores.len(),
        );
        // Per-case judge verdict → /v1/scores (queryable per case, not just the run aggregate),
        // carrying the merged provenance of every candidate judged for this cell rather than a
        // free-text "k=0.82 …" restatement of numbers already in `value`.
        let mut detail = merge_details(&cell.cand_details);
        detail.generation = facts;
        crate::answers::attach(&mut detail, cell.answer.as_deref(), cx.p.store_answers);
        if let Some(d) = detail.determinism.as_deref() {
            let stamp = if d == "exact" {
                Determinism::Exact
            } else {
                Determinism::BestEffort
            };
            self.target_determinism = Some(
                self.target_determinism
                    .map_or(stamp, |prev| prev.weakest(stamp)),
            );
        }
        if detail.injection_suspected == Some(true) {
            self.injected += 1;
            eprintln!(
                "  case {}: self.judged content imitated a prompt boundary (neutralized) — treat this \
                 score as attacker-adjacent",
                i + 1
            );
        }
        let score = json!({
            "project_id": bench.project_id,
            "rubric": format!("{}:{label}#case{}", bench.name, i + 1),
            // This label embeds the case index, so it is unique per case — which is what
            // made every compare cell its own alert window and stopped any of them ever
            // accumulating. The kind is what lets the alert path roll them back up.
            "kind": ScoreKind::CompareCell.as_str(),
            "rubric_id": bench.rubric_id,
            "run_id": run_id, "case_index": i as u32 + 1,
            "value": r3(case_score), "max": 1.0, "pass": case_pass,
            "reasoning": weakest_reasoning(&detail),
            "detail": detail,
            "scored_by": format!("{jp}/{jm}"),
            "cost_usd": cell.case_judge_cost,
        });
        // Best-effort: a transient post failure must not abort a long comparison run — but it
        // must not vanish either. Log it and count it into the run report, so "the scores are
        // missing" is a recorded fact rather than something an operator has to infer.
        if let Err(e) = post(cli, http, "/v1/scores", &score) {
            eprintln!(
                "  case {}: score post failed (verdict not persisted): {e}",
                i + 1
            );
            self.score_post_failures += 1;
        }
    }
}
