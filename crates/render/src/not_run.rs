//! Cells a spent seat kept from running, printed under a comparison (track residue).
//!
//! The table's `Err` column counts cells that were attempted and produced nothing. A cell the
//! seat's allowance never reached is neither an error nor a low score, and a row whose mean is
//! over two of twelve cases must say so where the table is read. Derives nothing: the runner
//! counts, this prints, and a summary with no such cell renders exactly as it always did.

use serde_json::Value;

use crate::md::{s, u};

/// The note for the rows that carry a `not_run` count, or `None` when none does.
pub(crate) fn note(targets: &[Value]) -> Option<String> {
    let stopped: Vec<String> = targets
        .iter()
        .filter(|r| u(r, "not_run") > 0)
        .map(|r| format!("{} ({})", s(r, "label"), u(r, "not_run")))
        .collect();
    if stopped.is_empty() {
        return None;
    }
    Some(format!(
        "\n**PARTIAL — seat spent; case(s) NOT RUN: {}.** These are not failures: no score was \
         written for them, they are not in `Err`, and they are in no paired test.\n",
        stopped.join(", ")
    ))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    #[test]
    fn a_stopped_row_is_named_and_a_clean_matrix_prints_nothing() {
        let clean = [json!({ "label": "a", "errored": 0 })];
        assert_eq!(super::note(&clean), None);
        let rows = [
            json!({ "label": "a", "errored": 0 }),
            json!({ "label": "agent:claude-code@0123456789ab/sonnet", "errored": 0, "not_run": 2 }),
        ];
        let note = super::note(&rows).expect("a note");
        assert!(
            note.contains("agent:claude-code@0123456789ab/sonnet (2)"),
            "{note}"
        );
        assert!(!note.contains("a ("), "{note}");
        assert!(note.contains("not failures"), "{note}");
    }
}
