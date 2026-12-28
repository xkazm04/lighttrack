//! What one online-scoring cycle did, for the log, the exit code and the job result.
//!
//! `score` and `score-traces` used to return success whenever the cycle *ran* — even when every
//! judge call in it failed — and dropped the spend of the calls that failed. A cycle that had work
//! and scored none of it is a failure, and it still cost money; both are said here, once, for both
//! scorers.

use std::collections::HashMap;

use lighttrack_core::ModelPriceRow;
use lighttrack_engine::Spend;
use serde_json::{json, Value};

use crate::rubric::tally::spend_cost;

/// Attempts an item gets inside one daemon process before it is set aside. A failing item that is
/// re-judged every interval is re-paid forever; three tries separates a transient outage from an
/// item the judge cannot handle. Per-process by design: a `--once` run or a queue job is a fresh
/// process, bounded instead by its `--limit` — see [`RetryLedger`].
pub(crate) const MAX_ATTEMPTS: u32 = 3;

/// One cycle's outcome.
#[derive(Default)]
pub(crate) struct CycleStats {
    pub(crate) scored: usize,
    pub(crate) judge_failed: usize,
    /// A paid verdict that could not be stored (it will be re-judged next cycle).
    pub(crate) post_failed: usize,
    /// A trace whose detail could not be read: skipped, not judged, not fatal to the cycle.
    pub(crate) fetch_failed: usize,
    /// Items set aside this cycle because they already failed [`MAX_ATTEMPTS`] times.
    pub(crate) capped: usize,
    /// What the calls that produced no verdict still cost.
    pub(crate) failed_spend: Spend,
    pub(crate) failed_cost_usd: f64,
    pub(crate) failed_cost_priced: bool,
    /// What a screened or whole-trace cycle did stage by stage (M34); `None` for every other cycle.
    pub(crate) stages: Option<crate::score_traces::StageReport>,
}

impl CycleStats {
    pub(crate) fn failures(&self) -> usize {
        self.judge_failed + self.post_failed + self.fetch_failed
    }

    /// Work was available and none of it was scored: the cycle failed, however politely it returned.
    pub(crate) fn scored_nothing_with_work(&self) -> bool {
        self.scored == 0 && self.failures() > 0
    }

    /// Price the failed calls' spend (call once per cycle, after the loop).
    pub(crate) fn price(&mut self, prices: &[ModelPriceRow], provider: &str, model: &str) {
        let (c, priced) = spend_cost(&self.failed_spend, prices, provider, model);
        self.failed_cost_usd = c;
        self.failed_cost_priced = priced;
    }

    /// The per-cycle line: counts always, spend when failed calls burned any.
    pub(crate) fn summary(&self) -> String {
        let mut s = format!(
            "cycle: scored {}, failed {} (judge {}, post {}, fetch {}), set aside {}",
            self.scored,
            self.failures(),
            self.judge_failed,
            self.post_failed,
            self.fetch_failed,
            self.capped
        );
        if self.failed_spend.tokens() > 0 || self.failed_cost_usd > 0.0 {
            s.push_str(&format!(
                "; failed judge calls cost ${:.5} ({} tokens){}",
                self.failed_cost_usd,
                self.failed_spend.tokens(),
                if self.failed_cost_priced {
                    ""
                } else {
                    " — unpriced model, undercounted"
                }
            ));
        }
        s
    }

    /// The error a one-shot run exits with when the cycle scored nothing it had work for.
    pub(crate) fn failure_error(&self) -> anyhow::Error {
        anyhow::anyhow!(
            "scoring cycle had work but scored nothing: {} judge failure(s), {} post failure(s), \
             {} fetch failure(s). Nothing new was stored; see the lines above for each cause.",
            self.judge_failed,
            self.post_failed,
            self.fetch_failed
        )
    }

    /// The job result's scoring counts.
    pub(crate) fn to_json(&self) -> Value {
        let mut v = json!({
            "scored": self.scored,
            "failed": self.failures(),
            "judge_failed": self.judge_failed,
            "post_failed": self.post_failed,
            "fetch_failed": self.fetch_failed,
            "set_aside": self.capped,
            "failed_spend": {
                "cost_usd": self.failed_cost_usd,
                "priced": self.failed_cost_priced,
                "input_tokens": self.failed_spend.input_tokens,
                "output_tokens": self.failed_spend.output_tokens,
            },
        });
        if let Some(s) = &self.stages {
            v["stages"] = s.to_json();
        }
        v
    }
}

/// Failures per item id inside one process. A daemon re-fetches the same unscored items every
/// interval, so without this an item the judge cannot score is re-paid on every tick; after
/// [`MAX_ATTEMPTS`] it is set aside (and said so) until the process restarts.
///
/// Not persisted: a durable cap needs the failure recorded server-side (the queue has no per-event
/// state), which is an API change. `--once` runs and queue jobs are bounded by `--limit` per run
/// instead.
#[derive(Default)]
pub(crate) struct RetryLedger {
    failures: HashMap<String, u32>,
}

impl RetryLedger {
    pub(crate) fn allows(&self, id: &str) -> bool {
        self.failures.get(id).copied().unwrap_or(0) < MAX_ATTEMPTS
    }

    /// Record a failure; returns true when this one exhausts the item's attempts.
    pub(crate) fn failed(&mut self, id: &str) -> bool {
        let n = self.failures.entry(id.to_string()).or_insert(0);
        *n += 1;
        *n == MAX_ATTEMPTS
    }

    pub(crate) fn succeeded(&mut self, id: &str) {
        self.failures.remove(id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cycle_that_scored_nothing_while_having_failures_is_a_failure() {
        let mut s = CycleStats::default();
        assert!(!s.scored_nothing_with_work(), "no work is not a failure");
        s.judge_failed = 2;
        assert!(s.scored_nothing_with_work());
        s.scored = 1;
        assert!(
            !s.scored_nothing_with_work(),
            "partial success stays ok, loudly"
        );
        assert!(s.summary().contains("failed 2"));
    }

    #[test]
    fn failed_spend_is_priced_and_disclosed() {
        let mut s = CycleStats::default();
        s.failed_spend.cost_usd = Some(0.02);
        s.failed_spend.input_tokens = 10;
        s.price(&[], "p", "m");
        assert!(s.summary().contains("$0.02000"));
        assert_eq!(s.to_json()["failed_spend"]["input_tokens"], 10);
    }

    #[test]
    fn an_item_is_set_aside_after_its_third_failure_and_forgiven_on_success() {
        let mut l = RetryLedger::default();
        assert!(!l.failed("e"));
        assert!(!l.failed("e"));
        assert!(l.allows("e"));
        assert!(l.failed("e"), "the third failure exhausts it");
        assert!(!l.allows("e"));
        assert!(l.allows("other"));
        l.succeeded("e");
        assert!(l.allows("e"));
    }
}
