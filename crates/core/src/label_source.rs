//! Where a label came from: a person, or an outcome policy (track residue, M32).
//!
//! A derived label lives in the same `labels` table as a hand-entered one and pairs with the same
//! verdicts, so without a partition one outcome label silently replaces a hand label in κ — the
//! pairing keeps the newest label per event, whoever wrote it. The partition is this type, applied
//! before pairing: `human` (the default, and every label written before outcomes existed) or one
//! policy's derived labels.
//!
//! The source is read off the `labeler` string. That is safe only because the prefix is
//! **reserved**: the label door refuses a hand-posted labeler that starts with `outcome:`, so the
//! derive door is the only writer of it.

/// Reserved labeler prefix. Only the derive door writes it.
pub const OUTCOME_LABELER_PREFIX: &str = "outcome:";

/// Longest policy name. A name is part of a labeler string and of a route path.
pub const MAX_POLICY_NAME: usize = 64;

/// Which labels a calibration is measured against.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LabelSource {
    /// Every label whose labeler is not reserved for a policy.
    Human,
    /// One policy's derived labels; `version: None` on the wire means "the newest version".
    Outcome {
        policy: String,
        version: Option<u32>,
    },
}

/// Is `name` usable as a policy name: one lowercase token of letters, digits, `-`, `_`, `.`?
/// Narrow on purpose — the name is embedded in `outcome:<name>@v<n>`, so `:` and `@` would make a
/// labeler ambiguous.
pub fn valid_policy_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_POLICY_NAME
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '-' | '_' | '.'))
}

impl LabelSource {
    /// Parse the wire form: `human`, or `outcome:<policy>[@v<n>]`.
    pub fn parse(wire: &str) -> Result<Self, String> {
        let w = wire.trim();
        if w.eq_ignore_ascii_case("human") {
            return Ok(LabelSource::Human);
        }
        let bad =
            || format!("label_source must be 'human' or 'outcome:<policy>[@v<n>]', got '{wire}'");
        let rest = w.strip_prefix(OUTCOME_LABELER_PREFIX).ok_or_else(bad)?;
        let (policy, version) = match rest.split_once("@v") {
            Some((p, v)) => (p, Some(v.parse::<u32>().map_err(|_| bad())?)),
            None => (rest, None),
        };
        if !valid_policy_name(policy) || version == Some(0) {
            return Err(bad());
        }
        Ok(LabelSource::Outcome {
            policy: policy.to_string(),
            version,
        })
    }

    /// The wire form, the inverse of [`LabelSource::parse`].
    pub fn to_wire(&self) -> String {
        match self {
            LabelSource::Human => "human".to_string(),
            LabelSource::Outcome {
                policy,
                version: Some(v),
            } => labeler_for(policy, *v),
            LabelSource::Outcome {
                policy,
                version: None,
            } => format!("{OUTCOME_LABELER_PREFIX}{policy}"),
        }
    }

    /// The source a stored labeler implies. A reserved-prefix labeler that does not parse (written
    /// by a newer binary) still reads as an outcome source, never as human: misfiling a derived
    /// label as a hand label is the one mistake the partition exists to prevent.
    pub fn of_labeler(labeler: &str) -> Self {
        if !is_outcome_labeler(labeler) {
            return LabelSource::Human;
        }
        // Sliced from the trimmed text: `is_outcome_labeler` matched the prefix there, so the cut
        // is on a character boundary whatever whitespace led the original.
        let rest = &labeler.trim_start()[OUTCOME_LABELER_PREFIX.len()..];
        Self::parse(labeler).unwrap_or(LabelSource::Outcome {
            policy: rest.to_string(),
            version: None,
        })
    }

    /// Does a label written by `labeler` belong to this source? An unversioned outcome source
    /// admits every version of its policy; callers that mean "the newest" resolve it first.
    pub fn admits(&self, labeler: &str) -> bool {
        match (self, Self::of_labeler(labeler)) {
            (LabelSource::Human, LabelSource::Human) => true,
            (
                LabelSource::Outcome { policy, version },
                LabelSource::Outcome {
                    policy: p,
                    version: v,
                },
            ) => *policy == p && (version.is_none() || *version == v),
            _ => false,
        }
    }

    /// What a calibration record stores: `None` for human (so every existing row qualifies as
    /// human without a backfill), the wire form for an outcome source.
    pub fn stored(&self) -> Option<String> {
        match self {
            LabelSource::Human => None,
            other => Some(other.to_wire()),
        }
    }
}

/// Does this labeler carry the reserved prefix? Case-insensitive, so `Outcome:x` cannot slip a
/// hand label past the door and still read as derived to a human eye.
pub fn is_outcome_labeler(labeler: &str) -> bool {
    labeler
        .trim_start()
        .get(..OUTCOME_LABELER_PREFIX.len())
        .is_some_and(|p| p.eq_ignore_ascii_case(OUTCOME_LABELER_PREFIX))
}

/// The labeler the derive door writes for one policy version: `outcome:<policy>@v<n>`.
pub fn labeler_for(policy: &str, version: u32) -> String {
    format!("{OUTCOME_LABELER_PREFIX}{policy}@v{version}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_wire_form_round_trips() {
        for w in ["human", "outcome:github-labels", "outcome:github-labels@v3"] {
            assert_eq!(LabelSource::parse(w).expect(w).to_wire(), w);
        }
        for bad in [
            "",
            "people",
            "outcome:",
            "outcome:a b",
            "outcome:x@v0",
            "outcome:x@vz",
            "outcome:X",
        ] {
            assert!(LabelSource::parse(bad).is_err(), "{bad}");
        }
    }

    /// The default partition: everything not reserved is human, so results computed before outcomes
    /// existed do not move.
    #[test]
    fn human_admits_every_labeler_that_is_not_reserved() {
        let h = LabelSource::Human;
        for l in [
            "maintainers@kubernetes",
            "import:golden.jsonl",
            "me",
            "outcomes-team",
        ] {
            assert!(h.admits(l), "{l}");
        }
        for l in ["outcome:github-labels@v1", "Outcome:x@v2", " outcome:y"] {
            assert!(!h.admits(l), "{l}");
        }
    }

    #[test]
    fn an_outcome_source_admits_its_own_policy_and_version_only() {
        let any = LabelSource::parse("outcome:gh").expect("parse");
        let v2 = LabelSource::parse("outcome:gh@v2").expect("parse");
        assert!(any.admits("outcome:gh@v1") && any.admits("outcome:gh@v2"));
        assert!(v2.admits("outcome:gh@v2") && !v2.admits("outcome:gh@v1"));
        assert!(!any.admits("outcome:other@v1") && !any.admits("a person"));
    }

    #[test]
    fn human_stores_as_null_and_an_outcome_source_as_its_wire_form() {
        assert_eq!(LabelSource::Human.stored(), None);
        assert_eq!(
            LabelSource::parse("outcome:gh@v2").expect("parse").stored(),
            Some("outcome:gh@v2".to_string())
        );
        assert_eq!(labeler_for("gh", 2), "outcome:gh@v2");
    }

    /// A reserved labeler this binary cannot parse is still not a hand label.
    #[test]
    fn an_unparseable_reserved_labeler_is_never_human() {
        assert_ne!(
            LabelSource::of_labeler("outcome:weird name@v9"),
            LabelSource::Human
        );
        // Wide leading whitespace: the prefix is found after it, and the cut must be too.
        assert_ne!(
            LabelSource::of_labeler("\u{2003}\u{2003}\u{2003}Outcome:x"),
            LabelSource::Human
        );
    }
}
