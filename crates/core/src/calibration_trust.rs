//! The trust rule: what a calibration must show before a judge is **trusted** (WP7).
//!
//! Trust used to be `kappa >= bar` over any `n >= 1`, on whatever κ a client posted. Real
//! calibrations at n=2, n=4 and n=33-with-3-failures all came back trusted, and `low_n` was a
//! disclosure nobody had to read. Trust is now *earned*: a κ that clears the bar, over enough pairs,
//! with enough of each human class that the κ is not resting on a handful of minority cases — and a
//! claim whose class balance nobody can see certifies nothing.
//!
//! Every constant lives here, so the runner, the server and docs/CALIBRATION.md cannot disagree.
//! Rationale (registry: judge-calibration-and-drift / golden-set-agreement-measurement): a few dozen
//! stratified items pin κ to a usable band for a roughly balanced criterion; below that every κ is
//! an interval, not a point; κ is degenerate under extreme class imbalance; a never-calibrated judge
//! is `unknown`, never `trusted`.

use serde::{Deserialize, Serialize};

/// The lowest κ bar the server will certify trust against. An operator may demand MORE agreement;
/// never less, or a `manage` key could declare trust by sending `kappa_bar: 0`.
pub const KAPPA_BAR_FLOOR: f64 = 0.6;

/// Fewest pairs a trusted calibration may rest on — "a few dozen". Binding since WP7: below it the
/// verdict is `untrusted` with an `insufficient` reason, whatever κ says.
pub const MIN_TRUST_N: u32 = 30;

/// Kept for the `low_n` disclosure: the same number as [`MIN_TRUST_N`], now binding rather than
/// advisory.
pub const LOW_N_ADVISORY: u32 = MIN_TRUST_N;

/// Fewest human labels in EACH class (pass and fail). κ is chance-corrected against the class
/// balance; with three failures among thirty-three, one flipped verdict moves κ by more than the
/// whole margin a bar is read against.
pub const MIN_CLASS_N: u32 = 10;

/// A calibration of zero pairs measured nothing and is refused outright.
pub const MIN_CALIBRATION_N: u32 = 1;

/// The bar actually applied for a caller-supplied `kappa_bar`: raised, never lowered below the floor.
pub fn effective_bar(kappa_bar: f64) -> f64 {
    kappa_bar.max(KAPPA_BAR_FLOOR)
}

/// The κ half of the trust rule: a *defined* κ over at least one pair that clears the bar. The full
/// rule adds the sample and class minimums — see [`trust_blockers`].
pub fn certifies(n: u32, kappa: Option<f64>, kappa_bar: f64) -> bool {
    n >= MIN_CALIBRATION_N && kappa.is_some_and(|k| k >= effective_bar(kappa_bar))
}

/// Who computed the κ on a record.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum CalibrationProvenance {
    /// A client computed the metrics and posted them (`POST /v1/calibrations`, `lt-runner
    /// calibrate`). The default, and what every pre-WP7 row is: the server never saw the pairs.
    #[default]
    ClientClaimed,
    /// The server paired stored verdicts with stored labels and computed the metrics itself
    /// (`POST /v1/calibrations/compute`).
    ServerComputed,
}

impl CalibrationProvenance {
    pub fn as_str(self) -> &'static str {
        match self {
            CalibrationProvenance::ClientClaimed => "client_claimed",
            CalibrationProvenance::ServerComputed => "server_computed",
        }
    }

    /// A stored column back to the enum. Anything unknown (or NULL, a pre-WP7 row) reads as
    /// client-claimed: the weaker claim is the safe default.
    pub fn parse(s: Option<&str>) -> Self {
        match s {
            Some("server_computed") => CalibrationProvenance::ServerComputed,
            _ => CalibrationProvenance::ClientClaimed,
        }
    }
}

/// The class balance and secondary metrics a κ rests on. Optional on a record: a client-claimed
/// record without it cannot be trusted, because nobody can see what its κ stood on.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct CalibrationEvidence {
    /// Pairs the human passed / failed.
    pub human_pass: u32,
    pub human_fail: u32,
    /// Pairs the judge passed / failed.
    pub judge_pass: u32,
    pub judge_fail: u32,
    /// The pass threshold both sides were binarized at, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub threshold: Option<f64>,
    /// Raw pass/fail agreement rate (reported, never trusted alone).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agreement: Option<f64>,
    /// mean(judge) − mean(human): > 0 ⇒ the judge is more generous.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bias: Option<f64>,
    /// How often the judge disagreed with itself when re-run unchanged (`calibrate --repeat N`).
    /// Client-reported, like the counts above. `None` = never measured.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repeatability: Option<Repeatability>,
    /// The best rule with no model on the same labels. Qualifies the κ, never decides `trusted`.
    /// `None` = not measured (too few pairs, or nothing a rule could read).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub baseline: Option<crate::rule_baseline::RuleBaseline>,
}

/// The judge's repeatability floor on one record's dimension (or overall verdict): every item was
/// judged `repeats` times with everything held identical, and `flipped` items did not get the same
/// binarized verdict every time. A κ difference smaller than this flip rate is noise.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Repeatability {
    /// Judge runs per item (2..=10).
    pub repeats: u32,
    /// Items judged `repeats` times.
    pub items: u32,
    /// Items whose binarized verdict was not the same in every run.
    pub flipped: u32,
    /// `flipped / items`, in [0, 1].
    pub flip_rate: f64,
}

impl CalibrationEvidence {
    /// Counts only, from a client's `human_pass` / `judge_pass` over `n`.
    pub fn from_counts(n: u32, human_pass: u32, judge_pass: u32) -> Self {
        Self {
            human_pass,
            human_fail: n.saturating_sub(human_pass),
            judge_pass,
            judge_fail: n.saturating_sub(judge_pass),
            ..Default::default()
        }
    }
}

/// Why a measurement is not trusted — empty means trusted. Each entry starts with a stable code
/// (`kappa_below_bar`, `insufficient_n`, `insufficient_class`, `no_class_counts`) followed by `: `
/// and a human sentence, so a consumer can switch on the prefix.
pub fn trust_blockers(
    n: u32,
    kappa: Option<f64>,
    kappa_bar: f64,
    evidence: Option<&CalibrationEvidence>,
) -> Vec<String> {
    let mut out = Vec::new();
    let bar = effective_bar(kappa_bar);
    match kappa {
        None => out.push("kappa_below_bar: kappa is undefined (one class on a side)".into()),
        Some(k) if !certifies(n, Some(k), kappa_bar) => {
            out.push(format!("kappa_below_bar: kappa {k:.3} < bar {bar:.3}"))
        }
        _ => {}
    }
    if n < MIN_TRUST_N {
        out.push(format!(
            "insufficient_n: n={n} < {MIN_TRUST_N}; a kappa this small-sampled is an interval, not a point"
        ));
    }
    match evidence {
        None => out.push(
            "no_class_counts: the class balance this kappa rests on was never reported, so it cannot be trusted"
                .into(),
        ),
        Some(e) => {
            let minority = e.human_pass.min(e.human_fail);
            if minority < MIN_CLASS_N {
                out.push(format!(
                    "insufficient_class: human labels are {} pass / {} fail; each class needs >= {MIN_CLASS_N}",
                    e.human_pass, e.human_fail
                ));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(hp: u32, hf: u32) -> CalibrationEvidence {
        CalibrationEvidence {
            human_pass: hp,
            human_fail: hf,
            judge_pass: hp,
            judge_fail: hf,
            ..Default::default()
        }
    }

    #[test]
    fn a_strong_kappa_over_a_tiny_set_is_not_trusted() {
        let b = trust_blockers(4, Some(0.9), 0.6, Some(&ev(2, 2)));
        assert!(b.iter().any(|r| r.starts_with("insufficient_n")), "{b:?}");
        assert!(
            b.iter().any(|r| r.starts_with("insufficient_class")),
            "{b:?}"
        );
    }

    #[test]
    fn three_failures_in_thirty_three_cannot_certify() {
        let b = trust_blockers(33, Some(1.0), 0.6, Some(&ev(30, 3)));
        assert_eq!(b.len(), 1, "{b:?}");
        assert!(b[0].starts_with("insufficient_class"));
    }

    #[test]
    fn a_claim_without_class_counts_is_never_trusted() {
        let b = trust_blockers(500, Some(0.95), 0.6, None);
        assert_eq!(b.len(), 1);
        assert!(b[0].starts_with("no_class_counts"));
    }

    #[test]
    fn a_balanced_well_sampled_kappa_over_the_bar_is_trusted() {
        assert!(trust_blockers(40, Some(0.7), 0.6, Some(&ev(20, 20))).is_empty());
        assert!(trust_blockers(30, Some(0.6), 0.6, Some(&ev(20, 10))).is_empty());
        // The floor still holds: a caller bar of 0 does not certify 0.5.
        assert!(!trust_blockers(40, Some(0.5), 0.0, Some(&ev(20, 20))).is_empty());
    }

    #[test]
    fn provenance_reads_unknown_and_null_as_client_claimed() {
        assert_eq!(
            CalibrationProvenance::parse(None),
            CalibrationProvenance::ClientClaimed
        );
        assert_eq!(
            CalibrationProvenance::parse(Some("server_computed")),
            CalibrationProvenance::ServerComputed
        );
        assert_eq!(
            CalibrationProvenance::parse(Some("weird")),
            CalibrationProvenance::ClientClaimed
        );
    }
}
