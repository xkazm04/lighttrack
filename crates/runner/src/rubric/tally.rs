//! What a rubric run could not score, tallied for the report.
//!
//! A case with no verdict is not a failing case and not a missing one: it is *unverified*,
//! *unparseable* or *call-failed*, and each says something different about the run. Kept beside
//! `rubric.rs` so the run loop folds one value instead of four counters.

use lighttrack_engine::{FailKind, Failed, RubricOutcome};
use serde_json::{json, Value};

/// Cases without a verdict, by kind, plus the dimensions voided inside cases that did get one.
#[derive(Default)]
pub(crate) struct FailTally {
    pub(crate) unparseable: u32,
    /// A gating dimension never ran (or nothing was measured): no verdict, never a pass.
    pub(crate) unverified: u32,
    pub(crate) call_failed: u32,
    /// Non-gating dimensions voided inside judged cases — excluded from their overall, counted here
    /// so the exclusion is disclosed rather than silent.
    pub(crate) voided_dimensions: u32,
}

impl FailTally {
    pub(crate) fn record(&mut self, f: &Failed) {
        match f.kind {
            FailKind::Unparseable => self.unparseable += 1,
            FailKind::Unverified => self.unverified += 1,
            FailKind::Call => self.call_failed += 1,
        }
    }

    pub(crate) fn note_voids(&mut self, o: &RubricOutcome) {
        self.voided_dimensions += o.dimensions.iter().filter(|d| d.voided).count() as u32;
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
    pub(crate) fn stamp(&self, report: &mut Value) {
        report["unparseable_cases"] = json!(self.unparseable);
        report["unverified_cases"] = json!(self.unverified);
        report["call_failed_cases"] = json!(self.call_failed);
        report["voided_dimensions"] = json!(self.voided_dimensions);
    }

    /// Recommendation lines for what did not get scored; empty when everything did.
    pub(crate) fn notes(&self, dropped_samples: u32) -> Vec<String> {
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
        t.stamp(&mut report);
        assert_eq!(report["unverified_cases"], 2);
        assert!(t.notes(0).iter().any(|n| n.contains("no verdict")));
    }
}
