//! The anchored paired delta (track residue, M32): a paired difference whose per-case scores come
//! from something a person did, not from a judge.
//!
//! A judge-scored paired test asks "did the judge's scores move". An anchored one asks the same
//! question of scores that are ground truth by construction: a hand label, or an outcome — what a
//! maintainer, a customer or a reviewer actually did with the answer. The arithmetic is the paired
//! z every other verdict here uses; what this type adds is the **source**, carried beside the
//! number so the two kinds of evidence are never printed as one.

use serde::{Deserialize, Serialize};

use super::paired::paired_z;

/// What the per-case scores of an anchored delta were anchored to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AnchorSource {
    /// Verdicts entered by hand.
    Label,
    /// Verdicts derived from recorded outcomes, or scored against an outcome's reference.
    Outcome,
}

impl AnchorSource {
    pub fn as_str(self) -> &'static str {
        match self {
            AnchorSource::Label => "label",
            AnchorSource::Outcome => "outcome",
        }
    }
}

/// A paired difference over cases both sides have an anchored score for.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct AnchoredDelta {
    pub source: AnchorSource,
    pub n: u32,
    /// Mean of `after − before`.
    pub mean_delta: f64,
    /// `null` when not finite: every pair moved by the same non-zero amount, so there is no
    /// spread to divide by, and `p` is 0.
    pub z: Option<f64>,
    pub p: f64,
}

/// The anchored paired delta over per-case differences. `None` below two pairs — no spread, no
/// test.
pub fn anchored_paired_delta(source: AnchorSource, deltas: &[f64]) -> Option<AnchoredDelta> {
    let (mean_delta, z, p) = paired_z(deltas)?;
    Some(AnchoredDelta {
        source,
        n: deltas.len() as u32,
        mean_delta,
        z: Some(z).filter(|z| z.is_finite()),
        p,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Lab #1's opus → sonnet swap by outcomes: 36 requests, five answers lost, none gained.
    /// mean = −5/36; sample variance = (5·(31/36)² + 31·(5/36)²)/35; z = mean / √(var/36).
    #[test]
    fn five_lost_of_thirty_six_is_the_published_delta() {
        let mut deltas = vec![0.0; 31];
        deltas.extend([-1.0; 5]);
        let d = anchored_paired_delta(AnchorSource::Outcome, &deltas).expect("a test");
        assert_eq!((d.source, d.n), (AnchorSource::Outcome, 36));
        assert!((d.mean_delta + 5.0 / 36.0).abs() < 1e-12);
        let var = (5.0 * (31.0_f64 / 36.0).powi(2) + 31.0 * (5.0_f64 / 36.0).powi(2)) / 35.0;
        let z = (-5.0 / 36.0) / (var / 36.0).sqrt();
        assert!((d.z.expect("finite") - z).abs() < 1e-9);
        assert!((z + 2.376).abs() < 1e-3, "{z}");
        assert!(d.p > 0.017 && d.p < 0.018, "{}", d.p);
    }

    #[test]
    fn the_source_is_carried_and_spelled_on_the_wire() {
        let d = anchored_paired_delta(AnchorSource::Label, &[0.5, -0.5, 0.25]).expect("a test");
        let v = serde_json::to_value(d).expect("json");
        assert_eq!(v["source"], "label");
        assert_eq!(v["n"], 3);
        assert_eq!(AnchorSource::Outcome.as_str(), "outcome");
        // One pair is not a test.
        assert!(anchored_paired_delta(AnchorSource::Label, &[0.5]).is_none());
        // A perfectly consistent shift has no finite z: null, with p = 0.
        let same = anchored_paired_delta(AnchorSource::Outcome, &[-1.0, -1.0, -1.0]).expect("test");
        assert_eq!((same.z, same.p), (None, 0.0));
    }
}
