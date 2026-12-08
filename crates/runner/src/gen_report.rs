//! What a run's candidate generation cost in *retries* and kept of the caller's schema, per target.
//!
//! A generation that succeeded on its third try looks identical to a first-try one in cost, tokens
//! and score; the engine's `attempts` and `schema` stamps are the only record. Folded here into one
//! small object per target so the report says which targets were flaky (retries) and which ran on a
//! weakened structured-output guarantee, the way `determinism` already folds its weakest value.

use serde_json::{json, Value};

use lighttrack_engine::{GenOutcome, SchemaEnforcement};

/// The two engine stamps for one generated candidate. `None` for a cell that failed to generate.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct CellGen {
    pub attempts: u32,
    pub schema: SchemaEnforcement,
}

impl CellGen {
    pub(crate) fn of(g: &GenOutcome) -> CellGen {
        CellGen {
            attempts: g.attempts,
            schema: g.schema,
        }
    }
}

/// One entry per target (in `labels` order) over its `n_c` cells (`cells` is target-major).
/// `retries` is attempts beyond the first, summed; `schema` is the weakest guarantee across the
/// target's generated candidates, `null` when none generated.
pub(crate) fn by_target(labels: &[String], cells: &[Option<CellGen>], n_c: usize) -> Vec<Value> {
    labels
        .iter()
        .enumerate()
        .map(|(ti, label)| {
            let mine = &cells[ti * n_c..(ti + 1) * n_c];
            let generated: Vec<CellGen> = mine.iter().flatten().copied().collect();
            let attempts: u32 = generated.iter().map(|c| c.attempts).sum();
            let schema = generated
                .iter()
                .map(|c| c.schema)
                .reduce(SchemaEnforcement::weakest);
            json!({
                "target": label,
                "generated": generated.len(),
                "attempts": attempts,
                "retries": attempts.saturating_sub(generated.len() as u32),
                "schema": schema.map(SchemaEnforcement::as_str),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cell(attempts: u32, schema: SchemaEnforcement) -> Option<CellGen> {
        Some(CellGen { attempts, schema })
    }

    #[test]
    fn retries_and_the_weakest_schema_fold_per_target() {
        let labels = vec!["a".to_string(), "b".to_string(), "c".to_string()];
        let cells = vec![
            // a: one first-try, one that needed 3 attempts; schema weakens to partial.
            cell(1, SchemaEnforcement::Enforced),
            cell(3, SchemaEnforcement::Partial),
            // b: a failed cell and one shed.
            None,
            cell(1, SchemaEnforcement::Shed),
            // c: nothing generated.
            None,
            None,
        ];
        let out = by_target(&labels, &cells, 2);
        assert_eq!(out[0]["retries"], 2);
        assert_eq!(out[0]["generated"], 2);
        assert_eq!(out[0]["schema"], "partial");
        assert_eq!(out[1]["generated"], 1);
        assert_eq!(out[1]["schema"], "shed");
        assert_eq!(out[2]["schema"], Value::Null);
        assert_eq!(out[2]["retries"], 0);
    }

    #[test]
    fn a_target_that_never_asked_for_a_schema_stays_not_requested() {
        let cells = vec![cell(1, SchemaEnforcement::NotRequested)];
        let out = by_target(&["a".to_string()], &cells, 1);
        assert_eq!(out[0]["schema"], "not-requested");
    }
}
