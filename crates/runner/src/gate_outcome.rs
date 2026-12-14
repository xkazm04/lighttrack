//! How the gate names a judge trust that was measured against outcome-derived labels (track
//! residue, M32).
//!
//! `GET /v1/benchmarks/{id}/gate` reports `judge_trust.label_source`. It is `human`, or absent,
//! for the verdict every gate has always read. It is `outcome:<policy>@v<n>` only when the server
//! runs with `LIGHTTRACK_OUTCOME_TRUST=gate` and no human-sourced calibration exists — then the
//! trust is real but its ground truth is what the world did, not what a person entered, and a
//! reader of the build log must be able to tell. The exit code is not decided here: that is
//! `gate::decide`, which this module does not touch.

/// Is this label source an outcome policy's?
pub(crate) fn is_outcome(label_source: Option<&str>) -> bool {
    label_source.is_some_and(|s| s.starts_with("outcome:"))
}

/// The trust word as printed: `trusted (outcome)` when it was measured against derived labels.
pub(crate) fn shown(trust: &str, label_source: Option<&str>) -> String {
    if is_outcome(label_source) {
        format!("{trust} (outcome)")
    } else {
        trust.to_string()
    }
}

/// The `gate:` line that says where the trust came from; `None` for a human-sourced verdict,
/// which prints exactly what it always printed.
pub(crate) fn note(trust: Option<&str>, label_source: Option<&str>) -> Option<String> {
    let source = label_source.filter(|_| is_outcome(label_source))?;
    Some(format!(
        "judge trust '{}': measured against labels derived by `{source}`, not labels a person \
         entered",
        shown(trust.unwrap_or("unknown"), label_source)
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_outcome_source_changes_what_is_printed() {
        for human in [None, Some("human"), Some("")] {
            assert_eq!(shown("trusted", human), "trusted");
            assert_eq!(note(Some("trusted"), human), None);
        }
        let src = Some("outcome:github-labels@v1");
        assert_eq!(shown("trusted", src), "trusted (outcome)");
        let line = note(Some("untrusted"), src).expect("a note");
        assert!(line.contains("'untrusted (outcome)'"), "{line}");
        assert!(line.contains("outcome:github-labels@v1"), "{line}");
    }
}
