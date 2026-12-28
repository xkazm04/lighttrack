//! What the server refuses in a posted taxonomy or annotation (M34), as sentences a caller is shown.
//!
//! Beside the wire types rather than in the API, so a runner can check a proposed list before it
//! spends a round trip on it.

use std::collections::BTreeSet;

use crate::failure_modes::{
    FailureMode, FailureTaxonomy, TraceAnnotation, MAX_FAILURE_MODES, MAX_MODE_EXAMPLES,
};

/// Longest mode key, in characters.
pub const MAX_MODE_KEY: usize = 64;
/// Longest taxonomy name, `proposed_by` and annotator, in bytes.
pub const MAX_TAXONOMY_TEXT: usize = 200;
/// Longest title, definition or single exclusion, in bytes. Every one of them travels in every
/// tagging prompt, so this bounds what one mode can cost per trace.
pub const MAX_MODE_TEXT: usize = 2_000;
/// Most exclusions one mode may carry.
pub const MAX_MODE_EXCLUSIONS: usize = 20;

/// Lowercase kebab-case: runs of `a-z0-9` joined by single dashes.
pub fn valid_mode_key(key: &str) -> bool {
    key.len() <= MAX_MODE_KEY
        && key.split('-').all(|run| {
            !run.is_empty()
                && run
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        })
}

/// Refuses rather than truncates: a clipped definition would still tag traces, under a meaning
/// nobody wrote.
pub(crate) fn bounded(what: &str, s: &str, max: usize) -> Result<(), String> {
    if s.trim().is_empty() || s.len() > max {
        return Err(format!("{what} must be non-blank and at most {max} bytes"));
    }
    Ok(())
}

/// A caller-supplied 0..1 strength. `NaN` fails the range check too.
pub(crate) fn unit(what: &str, v: f64) -> Result<(), String> {
    if (0.0..=1.0).contains(&v) {
        Ok(())
    } else {
        Err(format!(
            "{what} must be a finite number from 0 to 1, got {v}"
        ))
    }
}

/// A caller-supplied spend: absent, or a finite amount that is not negative.
pub(crate) fn spend(cost: Option<f64>) -> Result<(), String> {
    match cost {
        Some(c) if !c.is_finite() || c < 0.0 => {
            Err("cost_usd must be a finite number, 0 or more".to_string())
        }
        _ => Ok(()),
    }
}

/// The trace a screen or an annotation is about: the id as the ingest doors store it.
pub(crate) fn trace_ref(id: &str) -> Result<(), String> {
    if id.trim().is_empty() || !crate::trace_ref_within_bound(id) {
        return Err(format!(
            "trace_id must be non-blank and at most {} characters",
            crate::trace::MAX_TRACE_REF_LEN
        ));
    }
    Ok(())
}

impl FailureMode {
    fn validate(&self) -> Result<(), String> {
        if !valid_mode_key(&self.key) {
            return Err(format!(
                "mode key '{}' must be lowercase kebab-case (a-z, 0-9, single dashes) and at most \
                 {MAX_MODE_KEY} characters",
                self.key
            ));
        }
        let at = |field: &str| format!("mode '{}': {field}", self.key);
        bounded(&at("title"), &self.title, MAX_MODE_TEXT)?;
        bounded(&at("definition"), &self.definition, MAX_MODE_TEXT)?;
        if self.exclusions.len() > MAX_MODE_EXCLUSIONS {
            return Err(at(&format!(
                "at most {MAX_MODE_EXCLUSIONS} exclusions, got {}",
                self.exclusions.len()
            )));
        }
        for e in &self.exclusions {
            bounded(&at("each exclusion"), e, MAX_MODE_TEXT)?;
        }
        if self.example_trace_ids.len() > MAX_MODE_EXAMPLES {
            return Err(at(&format!(
                "at most {MAX_MODE_EXAMPLES} example traces, got {}",
                self.example_trace_ids.len()
            )));
        }
        for id in &self.example_trace_ids {
            trace_ref(id).map_err(|e| at(&format!("example {e}")))?;
        }
        Ok(())
    }
}

impl FailureTaxonomy {
    /// Check what a client chooses, returning the sentence a caller is shown.
    pub fn validate(&self) -> Result<(), String> {
        bounded("name", &self.name, MAX_TAXONOMY_TEXT)?;
        bounded("proposed_by", &self.proposed_by, MAX_TAXONOMY_TEXT)?;
        // An empty list would tag every failing trace `none_fit`, which reads as a finding.
        if self.modes.is_empty() || self.modes.len() > MAX_FAILURE_MODES {
            return Err(format!(
                "a taxonomy holds 1 to {MAX_FAILURE_MODES} modes, got {}",
                self.modes.len()
            ));
        }
        let mut seen = BTreeSet::new();
        for m in &self.modes {
            m.validate()?;
            if !seen.insert(m.key.as_str()) {
                return Err(format!("mode key '{}' appears twice", m.key));
            }
        }
        if self.last_new_mode_at.is_some_and(|n| n > self.traces_read) {
            return Err(
                "last_new_mode_at is a position among the traces read, so it cannot exceed \
                 traces_read"
                    .to_string(),
            );
        }
        Ok(())
    }
}

impl TraceAnnotation {
    /// Check the annotation against the taxonomy it is counted under. Whether that taxonomy is
    /// frozen is the caller's question: it is a conflict with stored state, not a malformed body.
    pub fn validate(&self, taxonomy: &FailureTaxonomy) -> Result<(), String> {
        trace_ref(&self.trace_id)?;
        bounded("annotator", &self.annotator, MAX_TAXONOMY_TEXT)?;
        bounded("evidence_digest", &self.evidence_digest, MAX_TAXONOMY_TEXT)?;
        spend(self.cost_usd)?;
        let mut seen = BTreeSet::new();
        for hit in &self.modes {
            if !taxonomy.modes.iter().any(|m| m.key == hit.key) {
                return Err(format!(
                    "mode '{}' is not in taxonomy '{}' v{}",
                    hit.key, taxonomy.name, taxonomy.version
                ));
            }
            if !seen.insert(hit.key.as_str()) {
                return Err(format!("mode '{}' is tagged twice", hit.key));
            }
            unit(&format!("mode '{}': score", hit.key), hit.score)?;
            if let Some(s) = &hit.evidence_span_id {
                trace_ref(s).map_err(|_| format!("mode '{}': bad evidence_span_id", hit.key))?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::failure_modes::{ModeHit, TaxonomyStatus};
    use crate::time::Timestamp;

    fn taxonomy(keys: &[&str]) -> FailureTaxonomy {
        FailureTaxonomy {
            id: "t".into(),
            project_id: "p".into(),
            name: "agent".into(),
            version: 1,
            status: TaxonomyStatus::Draft,
            modes: keys
                .iter()
                .map(|k| FailureMode {
                    key: (*k).into(),
                    title: "Title".into(),
                    definition: "What it is.".into(),
                    ..Default::default()
                })
                .collect(),
            traces_read: 10,
            last_new_mode_at: Some(4),
            proposed_by: "model:x".into(),
            created_at: Timestamp::now(),
            frozen_at: None,
            frozen_by: None,
        }
    }

    #[test]
    fn a_mode_key_is_kebab_unique_and_bounded() {
        for ok in ["wrong-tool", "a", "retry-3-times"] {
            assert!(valid_mode_key(ok), "{ok}");
        }
        for bad in ["", "Wrong", "a_b", "-a", "a-", "a--b", "a b", "é"] {
            assert!(!valid_mode_key(bad), "{bad}");
        }
        assert!(!valid_mode_key(&"a".repeat(MAX_MODE_KEY + 1)));

        assert_eq!(taxonomy(&["a", "b"]).validate(), Ok(()));
        assert!(taxonomy(&["a", "a"])
            .validate()
            .unwrap_err()
            .contains("twice"));
        assert!(taxonomy(&[]).validate().is_err());
        let many: Vec<String> = (0..=MAX_FAILURE_MODES).map(|i| format!("m-{i}")).collect();
        let many: Vec<&str> = many.iter().map(String::as_str).collect();
        assert!(taxonomy(&many).validate().is_err());
        assert_eq!(taxonomy(&many[1..]).validate(), Ok(()));
    }

    #[test]
    fn a_taxonomy_names_the_field_it_refused() {
        let with = |f: fn(&mut FailureTaxonomy)| {
            let mut t = taxonomy(&["a"]);
            f(&mut t);
            t.validate().unwrap_err()
        };
        assert!(with(|t| t.name = " ".into()).contains("name"));
        assert!(with(|t| t.modes[0].definition = String::new()).contains("definition"));
        assert!(with(|t| t.modes[0].example_trace_ids = vec!["t".into(); 11]).contains("example"));
        assert!(with(|t| t.last_new_mode_at = Some(11)).contains("last_new_mode_at"));
    }

    #[test]
    fn an_annotation_cites_only_its_taxonomys_modes_with_a_usable_score() {
        let t = taxonomy(&["wrong-tool"]);
        let with = |key: &str, score: f64| {
            TraceAnnotation {
                id: String::new(),
                project_id: "p".into(),
                trace_id: "tr".into(),
                taxonomy_id: "t".into(),
                modes: vec![ModeHit {
                    key: key.into(),
                    score,
                    evidence_span_id: None,
                }],
                none_fit: false,
                annotator: "model:x".into(),
                evidence_digest: "d".into(),
                cost_usd: None,
                created_at: Timestamp::now(),
            }
            .validate(&t)
        };
        assert_eq!(with("wrong-tool", 1.0), Ok(()));
        assert!(with("made-up", 1.0).unwrap_err().contains("not in"));
        for bad in [-0.1, 1.1, f64::NAN, f64::INFINITY] {
            assert!(with("wrong-tool", bad).is_err(), "{bad}");
        }
    }
}
