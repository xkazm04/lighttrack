//! The instrument a run was measured by: its judge and its rubric.
//!
//! Two runs of one target over one dataset are comparable only if the same thing scored them. A
//! baseline judged by another model, or under an edited rubric, differs from this run by the
//! instrument as well as by the candidate, and a paired test cannot tell the two apart.

use serde_json::Value;

use lighttrack_core::canonical_judge_key;

/// What scored a run, as far as its report recorded it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Instrument {
    /// Canonical `provider/model` judge key.
    pub(crate) judge: Option<String>,
    pub(crate) rubric_id: Option<String>,
}

impl Instrument {
    pub(crate) fn new(judge_spec: &str, rubric_id: Option<&str>) -> Instrument {
        Instrument {
            judge: Some(canonical_judge_key(judge_spec)),
            rubric_id: rubric_id.map(str::to_string),
        }
    }

    /// Read a run report's instrument. `judge` is the canonical key reports carry since the
    /// instrument became part of comparability; an older report that pinned only the raw
    /// `judge_model` is canonicalised from that. A report that recorded neither yields `None`.
    pub(crate) fn of_report(report: &Value) -> Instrument {
        let s = |k: &str| report.get(k).and_then(Value::as_str);
        Instrument {
            judge: s("judge")
                .or(s("judge_model"))
                .filter(|j| !j.is_empty())
                .map(canonical_judge_key),
            rubric_id: s("rubric_id").map(str::to_string),
        }
    }

    /// Whether a prior run with instrument `other` may be this run's baseline. Only a recorded
    /// **mismatch** refuses, with the leniency the dataset version gets: a legacy run that
    /// recorded nothing is still usable.
    pub(crate) fn comparable_with(&self, other: &Instrument) -> bool {
        let same = |a: &Option<String>, b: &Option<String>| match (a, b) {
            (Some(a), Some(b)) => a == b,
            _ => true,
        };
        same(&self.judge, &other.judge) && same(&self.rubric_id, &other.rubric_id)
    }

    /// `judge 'x', rubric 'y'`, for a caveat.
    pub(crate) fn describe(&self) -> String {
        format!(
            "judge '{}', rubric '{}'",
            self.judge.as_deref().unwrap_or("unrecorded"),
            self.rubric_id.as_deref().unwrap_or("unrecorded")
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_report_names_its_instrument_and_a_legacy_one_is_read_from_judge_model() {
        let new = Instrument::of_report(&json!({ "judge": "anthropic/haiku", "rubric_id": "r1" }));
        assert_eq!(new, Instrument::new("haiku", Some("r1")));
        let old = Instrument::of_report(&json!({ "judge_model": "haiku", "rubric_id": "r1" }));
        assert_eq!(old, new, "a bare judge_model is the same judge");
        assert_eq!(Instrument::of_report(&json!({})), Instrument::default());
    }

    #[test]
    fn only_a_recorded_mismatch_refuses() {
        let mine = Instrument::new("haiku", Some("r1"));
        assert!(mine.comparable_with(&Instrument::new("anthropic/haiku", Some("r1"))));
        assert!(!mine.comparable_with(&Instrument::new("opus", Some("r1"))));
        assert!(!mine.comparable_with(&Instrument::new("haiku", Some("r2"))));
        assert!(mine.comparable_with(&Instrument::default()), "legacy run");
    }
}
