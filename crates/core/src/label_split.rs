//! A label split: the labelled pairs of one (rubric, judge), cut in two by a rule.
//!
//! Tuning a judge against the same labels it is then scored on proves nothing: try ten thresholds
//! and one will look better by chance. So the pairs are cut into a **train** half, which every
//! candidate may be tried on as often as anyone likes, and a **sealed** half, which is read once,
//! for one chosen candidate, beside the stock judge.
//!
//! **The cut is a rule, not a draw.** `half = sha256(rubric_id ":" case_key)[0] & 1`. There is no
//! seed and no reroll, so nobody can redraw until a candidate wins, and every cell of a case lands
//! in the same half, because the verdicts of several targets on one case are not independent
//! evidence. The same rule means a second split of the same rubric and judge has the same sealed
//! cases: the result counts how often they were opened before
//! ([`crate::judge_trial::JudgeForgeResult::prior_unseals`]).
//!
//! `sealed` is this module's word only. It is not a held-out dataset tier and not an exam.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::judge_trial::{HalfKappa, JudgeForgeResult};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SplitHalf {
    /// Candidates are tried here, as often as wanted.
    Train,
    /// Read once, for one candidate.
    Sealed,
}

impl SplitHalf {
    pub fn as_str(self) -> &'static str {
        match self {
            SplitHalf::Train => "train",
            SplitHalf::Sealed => "sealed",
        }
    }

    /// Anything that is not `sealed` reads as `train`: an unknown value must never be mistaken
    /// for the half that is opened once.
    pub fn parse(s: &str) -> Self {
        match s {
            "sealed" => SplitHalf::Sealed,
            _ => SplitHalf::Train,
        }
    }
}

/// Which half a case of a rubric belongs to. `case_key` is [`crate::case_key::case_key`].
pub fn half_of(rubric_id: &str, case_key: &str) -> SplitHalf {
    let mut h = Sha256::new();
    h.update(rubric_id.as_bytes());
    h.update(b":");
    h.update(case_key.as_bytes());
    if h.finalize()[0] & 1 == 0 {
        SplitHalf::Train
    } else {
        SplitHalf::Sealed
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LabelSplit {
    #[serde(default = "crate::new_id")]
    pub id: String,
    #[serde(default)]
    pub project_id: String,
    pub rubric_id: String,
    /// Canonical `provider/model`.
    pub judge: String,
    /// Set when the split was limited to one benchmark's cells.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub benchmark_id: Option<String>,
    /// sha256 over the sorted labelled subjects and their human class: which pairs this split is
    /// of. A later read that finds other pairs refuses instead of answering about them.
    pub pairs_digest: String,
    pub train_n: u32,
    pub sealed_n: u32,
    pub train_cases: u32,
    pub sealed_cases: u32,
    /// The stock judge on the train half, at the rubric's own pass line.
    pub train_stock: HalfKappa,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unsealed_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unsealed_trial_id: Option<String>,
    /// Stock and the chosen candidate on the sealed half. Absent until the one unseal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sealed_result: Option<JudgeForgeResult>,
    /// The rubric version minted from a `better` result.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accepted_rubric_id: Option<String>,
    #[serde(default = "Utc::now")]
    pub created_at: DateTime<Utc>,
}

/// The one write that opens a split's sealed half.
#[derive(Debug, Clone, PartialEq)]
pub struct SplitUnseal {
    pub trial_id: String,
    pub result: JudgeForgeResult,
    pub at: DateTime<Utc>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::case_key::case_key;

    /// The rule is the contract: a changed hash would move stored splits' cases between halves
    /// and show the sealed half to candidates already tried. The expected column was computed
    /// outside this crate (`sha256(rubric + ":" + case_key)[0] & 1`), not by running `half_of`.
    #[test]
    fn the_half_of_a_case_is_fixed() {
        use SplitHalf::{Sealed as S, Train as T};
        let table = [
            ("rubric-a", "bench-1:1", T),
            ("rubric-a", "bench-1:2", S),
            ("rubric-a", "bench-1:3", T),
            ("rubric-a", "bench-1:4", S),
            ("rubric-a", "bench-2:1", T),
            ("rubric-b", "bench-1:1", T),
            ("rubric-b", "bench-1:2", T),
            ("k8s-issue-triage", "issue-triage:36", T),
            ("", "", S),
            ("rubric-a:bench-1", "1", T),
        ];
        for (rubric, case, want) in table {
            assert_eq!(half_of(rubric, case), want, "{rubric} {case}");
        }
    }

    /// Four targets answer one case; their cells share its key, so they share its half.
    #[test]
    fn every_cell_of_a_case_shares_a_half() {
        for case in 1..=36 {
            let key = case_key("bench", case);
            let first = half_of("rubric", &key);
            assert!((0..4).all(|_| half_of("rubric", &key) == first));
        }
        let halves: Vec<SplitHalf> = (1..=36)
            .map(|c| half_of("rubric", &case_key("bench", c)))
            .collect();
        let sealed = halves.iter().filter(|h| **h == SplitHalf::Sealed).count();
        assert!((9..=27).contains(&sealed), "a lopsided cut: {sealed} of 36");
    }

    #[test]
    fn an_unknown_half_is_never_read_as_sealed() {
        assert_eq!(SplitHalf::parse("sealed"), SplitHalf::Sealed);
        assert_eq!(SplitHalf::parse("train"), SplitHalf::Train);
        assert_eq!(SplitHalf::parse("SEALED"), SplitHalf::Train);
        assert_eq!(
            SplitHalf::parse(SplitHalf::Sealed.as_str()),
            SplitHalf::Sealed
        );
    }
}
