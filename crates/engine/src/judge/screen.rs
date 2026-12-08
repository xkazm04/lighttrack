//! Screening: a case already failed by a deterministic gate does not pay for model judgment.
//!
//! The deterministic dimensions are scored before any model call. When one of them carries a floor
//! and scored below it, the case's verdict is already decided — `pass` requires every floor to hold —
//! so the model-judged dimensions can change nothing but the overall's decimals. Asking the judge
//! anyway buys a number for a case that cannot pass, which is the spend this module refuses.

use lighttrack_core::Rubric;

use crate::scorers::DetScore;

/// Key of the first deterministic gating dimension whose measured score fell below its floor, when
/// there is model-judged work to skip. `None` otherwise — including for an all-deterministic rubric,
/// which has nothing to screen out, and for a *voided* dimension, which measured nothing and so
/// breaches nothing.
pub(crate) fn breached_floor(rubric: &Rubric, det: &[DetScore]) -> Option<String> {
    if rubric.dimensions.iter().all(|d| d.kind.is_mechanical()) {
        return None;
    }
    rubric.dimensions.iter().find_map(|d| {
        let floor = d.floor?;
        let score = det.iter().find(|s| s.key == d.key)?.score?;
        (score < floor).then(|| d.key.clone())
    })
}

/// The reasoning recorded on a model-judged dimension that was skipped, so the audit trail says it
/// was never asked rather than asked and silent.
pub(crate) fn skipped_reason(breached: &str) -> String {
    format!(
        "skipped: screened out by the deterministic floor breach on '{breached}'; \
         no judge call was made for this dimension"
    )
}
