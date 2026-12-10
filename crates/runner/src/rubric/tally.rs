//! What a rubric run could not score, tallied for the report.
//!
//! A case with no verdict is not a failing case and not a missing one: it is *unverified*,
//! *unparseable* or *call-failed*, and each says something different about the run. Kept beside
//! `rubric.rs` so the run loop folds one value instead of four counters.

use lighttrack_core::ModelPriceRow;
use lighttrack_engine::{FailKind, Failed, RubricOutcome, Spend};
use serde_json::{json, Value};

use crate::util::cost_or_book;

/// Cases without a verdict, by kind, plus the dimensions voided inside cases that did get one.
#[derive(Default)]
pub(crate) struct FailTally {
    pub(crate) unparseable: u32,
    /// A gating dimension never ran (or nothing was measured): no verdict, never a pass.
    pub(crate) unverified: u32,
    pub(crate) call_failed: u32,
    /// Judged cases a deterministic floor failed before any model was called.
    pub(crate) screened_cases: u32,
    /// Non-gating dimensions voided inside judged cases — excluded from their overall, counted here
    /// so the exclusion is disclosed rather than silent.
    pub(crate) voided_dimensions: u32,
    /// What the cases without a verdict (and any batch that died whole) still cost. Folded into the
    /// run's cost and tokens — a judge that fails more must not look cheaper — and disclosed apart.
    pub(crate) spend: Spend,
}

/// A spend's dollars: the provider's own figure when it gave one, else the book priced by tokens.
/// `(cost, priced)`; a spend that made no call is a free zero, not a missing price.
pub(crate) fn spend_cost(
    s: &Spend,
    prices: &[ModelPriceRow],
    provider: &str,
    model: &str,
) -> (f64, bool) {
    if s.cost_usd.is_none() && s.tokens() == 0 {
        return (0.0, true);
    }
    cost_or_book(
        s.cost_usd,
        prices,
        provider,
        model,
        Some(s.input_tokens),
        Some(s.output_tokens),
    )
}

impl FailTally {
    pub(crate) fn record(&mut self, f: &Failed) {
        self.add_spend(&f.spend);
        match f.kind {
            FailKind::Unparseable => self.unparseable += 1,
            FailKind::Unverified => self.unverified += 1,
            FailKind::Call => self.call_failed += 1,
        }
    }

    /// Fold in spend that belongs to no single case (a batch call that died whole).
    pub(crate) fn add_spend(&mut self, s: &Spend) {
        self.spend.add(s);
    }

    /// A judged case's voids (an outage; *skipped* and *not applicable* dimensions are not
    /// outages) and its screening.
    pub(crate) fn note_judged(&mut self, o: &RubricOutcome) {
        self.voided_dimensions += o
            .dimensions
            .iter()
            .filter(|d| d.voided && !d.skipped && !d.not_applicable)
            .count() as u32;
        self.screened_cases += u32::from(o.screened.is_some());
    }

    /// The run's status: `cancelled` wins, then `partial` when ANY case has no verdict — call-failed,
    /// unparseable or unverified. A mean over the cases that did get one says nothing about the rest
    /// (9 of 10 failing used to let the 1 survivor decide `passed`; all failing read as a scalar
    /// `regressed` over zero judged cases), so the run is never published under a verdict.
    pub(crate) fn run_status(&self, cancelled: bool, verdict: &'static str) -> &'static str {
        if cancelled {
            "cancelled"
        } else if self.cases() > 0 {
            "partial"
        } else {
            verdict
        }
    }

    pub(crate) fn cases(&self) -> u32 {
        self.unparseable + self.unverified + self.call_failed
    }

    /// The truthful reason a case was skipped — the error's kind, not a blanket "unparseable".
    pub(crate) fn label(kind: FailKind) -> &'static str {
        match kind {
            FailKind::Unparseable => "judge output unparseable",
            FailKind::Unverified => "unverified, no verdict",
            FailKind::Call => "judge call or check failed",
        }
    }

    /// Stamp the counters on the run report.
    pub(crate) fn stamp(&self, report: &mut Value, unscored_cost: f64) {
        report["unparseable_cases"] = json!(self.unparseable);
        report["unverified_cases"] = json!(self.unverified);
        report["call_failed_cases"] = json!(self.call_failed);
        report["voided_dimensions"] = json!(self.voided_dimensions);
        report["screened_cases"] = json!(self.screened_cases);
        report["unscored_spend"] = json!({
            "cost_usd": unscored_cost,
            "input_tokens": self.spend.input_tokens,
            "output_tokens": self.spend.output_tokens,
        });
    }

    /// Recommendation lines for what did not get scored; empty when everything did.
    pub(crate) fn notes(&self, dropped_samples: u32, unscored_cost: f64) -> Vec<String> {
        let mut out = Vec::new();
        if self.unparseable > 0 || dropped_samples > 0 {
            out.push(format!(
                "Judge emitted unparseable output: {} case(s) skipped, {dropped_samples} sample(s) \
dropped. Check the judge model/prompt — these scores are absent, not failing.",
                self.unparseable
            ));
        }
        if self.unverified > 0 {
            out.push(format!(
                "{} case(s) have no verdict: a gating dimension (one with a floor) could not be \
measured, so the case is unverified — neither passed nor failed. Fix the sandbox/check and re-run.",
                self.unverified
            ));
        }
        if self.call_failed > 0 {
            out.push(format!(
                "{} case(s) skipped because a judge call or local check failed (not a judge \
verdict).",
                self.call_failed
            ));
        }
        if self.screened_cases > 0 {
            out.push(format!(
                "{} case(s) were failed by a deterministic floor before any model was called; their model-judged dimensions are skipped (not scored) and excluded from those dimensions' means.",
                self.screened_cases
            ));
        }
        if self.spend.tokens() > 0 || unscored_cost > 0.0 {
            out.push(format!(
                "Judge calls behind cases with no verdict cost ${unscored_cost:.5} ({} tokens); that spend is included in the run's cost and total tokens.",
                self.spend.tokens()
            ));
        }
        if self.voided_dimensions > 0 {
            out.push(format!(
                "{} non-gating dimension(s) were voided (unavailable) and left out of their case's \
overall; those cases' scores rest on fewer dimensions.",
                self.voided_dimensions
            ));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lighttrack_engine::{EngineError, Spend};

    fn failed(kind: FailKind) -> Failed {
        // Constructed through the public conversion; the kind is then set as the engine would.
        let mut f = Failed::from(EngineError::Other("x".into()));
        f.kind = kind;
        f.spend = Spend::default();
        f
    }

    #[test]
    fn a_case_without_a_verdict_keeps_the_run_from_reading_green() {
        for kind in [FailKind::Unparseable, FailKind::Unverified, FailKind::Call] {
            let mut t = FailTally::default();
            assert_eq!(t.run_status(false, "passed"), "passed");
            t.record(&failed(kind));
            assert_eq!(t.run_status(false, "passed"), "partial");
            assert_eq!(t.run_status(false, "regressed"), "partial");
            assert_eq!(t.run_status(false, "no_baseline"), "partial");
            assert_eq!(t.run_status(true, "passed"), "cancelled");
        }
    }

    #[test]
    fn each_kind_is_counted_and_labelled_for_what_it_is() {
        let mut t = FailTally::default();
        t.record(&failed(FailKind::Unparseable));
        t.record(&failed(FailKind::Unverified));
        t.record(&failed(FailKind::Unverified));
        t.record(&failed(FailKind::Call));
        assert_eq!((t.unparseable, t.unverified, t.call_failed), (1, 2, 1));
        assert_eq!(t.cases(), 4);
        // A sandbox/transport failure is no longer called "judge output unparseable".
        assert_ne!(
            FailTally::label(FailKind::Call),
            FailTally::label(FailKind::Unparseable)
        );
        let mut report = json!({});
        t.stamp(&mut report, 0.0);
        assert_eq!(report["unverified_cases"], 2);
        assert!(t.notes(0, 0.0).iter().any(|n| n.contains("no verdict")));
    }

    #[test]
    fn a_failed_cases_spend_is_priced_and_a_callless_failure_is_free() {
        let spend = Spend {
            cost_usd: Some(0.04),
            input_tokens: 12,
            output_tokens: 8,
        };
        let (cost, priced) = spend_cost(&spend, &[], "p", "m");
        assert!(
            (cost - 0.04).abs() < 1e-12 && priced,
            "the provider's figure is trusted"
        );
        // Tokens with no price anywhere: zero dollars AND an unpriced flag, never a silent guess.
        let tokens_only = Spend {
            cost_usd: None,
            ..spend
        };
        assert_eq!(spend_cost(&tokens_only, &[], "p", "m"), (0.0, false));
        // A failure before any call spent nothing, and is not a missing price.
        assert_eq!(spend_cost(&Spend::default(), &[], "p", "m"), (0.0, true));
        let mut t = FailTally::default();
        t.record(&failed_with(spend));
        t.add_spend(&spend);
        assert_eq!(
            t.spend.input_tokens, 24,
            "case spend and orphan batch spend both land"
        );
    }

    fn failed_with(spend: Spend) -> Failed {
        let mut f = failed(FailKind::Call);
        f.spend = spend;
        f
    }
}
