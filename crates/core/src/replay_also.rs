//! A replay's second opinion (track residue, M32): the same cohort under the other scorer.
//!
//! A judge-scored replay shows only the regressions the judge can see. When the traffic also
//! carries outcomes with a reference, both arms can be scored against what actually happened, and
//! the two readings can disagree — an answer the judge passes on both sides and the maintainers
//! corrected on one. So when both scorers are available a replay runs both and prints them side by
//! side. One of them is the verdict (`ReplayBlock::scored_by`); the other is carried here, with
//! enough to be compared and nothing that would let it be mistaken for the verdict: it never
//! decides `status`, and a gate never reads it.

use serde::{Deserialize, Serialize};

use crate::replay::{ReplayJudge, ReplayPaired, Transitions};

/// The other scorer's reading of the cohort a [`ReplayBlock`](crate::ReplayBlock) is about.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReplayAlso {
    /// `judge` or `outcome_reference` — whichever the verdict was *not* scored by.
    pub scored_by: String,
    /// `<name>@v<n>` when this reading is the outcome-scored one.
    pub policy: Option<String>,
    /// Set when this reading is the judge-scored one.
    pub judge: Option<ReplayJudge>,
    pub paired: Option<ReplayPaired>,
    pub transitions: Transitions,
    /// Event ids, one per distinct input, exactly as the verdict's `flips` lists them.
    #[serde(default)]
    pub lost: Vec<String>,
    #[serde(default)]
    pub gained: Vec<String>,
    /// What this reading alone would have concluded. Printed, never acted on.
    pub status: String,
}

impl ReplayAlso {
    /// Requests this reading flipped that the verdict's did not, and the other way round — the
    /// regressions one scorer saw and the other passed on both sides.
    pub fn disagreement(&self, verdict_lost: &[String]) -> (Vec<String>, Vec<String>) {
        let only_here = self
            .lost
            .iter()
            .filter(|id| !verdict_lost.contains(id))
            .cloned()
            .collect();
        let only_verdict = verdict_lost
            .iter()
            .filter(|id| !self.lost.contains(id))
            .cloned()
            .collect();
        (only_here, only_verdict)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disagreement_names_what_each_scorer_alone_saw_lost() {
        let also = ReplayAlso {
            scored_by: "judge".into(),
            policy: None,
            judge: None,
            paired: None,
            transitions: Transitions::default(),
            lost: vec!["a".into(), "b".into()],
            gained: vec![],
            status: "passed".into(),
        };
        let (only_judge, only_outcome) = also.disagreement(&["b".to_string(), "c".to_string()]);
        assert_eq!(only_judge, vec!["a".to_string()]);
        assert_eq!(only_outcome, vec!["c".to_string()]);
        let v = serde_json::to_value(&also).expect("json");
        assert!(v["policy"].is_null() && v["judge"].is_null() && v["paired"].is_null());
    }
}
