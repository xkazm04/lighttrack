//! `MF-ANNOT-01`: the four behaviour hints are stated, agree with each other, and agree with the
//! HTTP method behind the tool (GET ⇒ read-only; anything else ⇒ not; DELETE ⇒ destructive).

use super::ToolView;
use crate::finding::{Finding, Severity};
use crate::inventory::Operation;

const DESTRUCTIVE_WORDS: &[&str] = &["delete", "remove", "destroy", "purge", "drop", "erase"];

pub(super) fn tool(v: &ToolView) -> Vec<Finding> {
    let a = v.annotations;
    let err = |msg: String| Finding::new("MF-ANNOT-01", Severity::Error, v.name, msg);
    let mut out = Vec::new();
    let missing: Vec<&str> = [
        ("readOnlyHint", a.read_only),
        ("destructiveHint", a.destructive),
        ("idempotentHint", a.idempotent),
        ("openWorldHint", a.open_world),
    ]
    .into_iter()
    .filter(|(_, h)| h.is_none())
    .map(|(n, _)| n)
    .collect();
    if !missing.is_empty() {
        out.push(err(format!(
            "unstated hints: {}; set all four explicitly — a client must not guess whether a tool \
             changes or deletes data",
            missing.join(", ")
        )));
    }
    if a.read_only == Some(true) && a.destructive == Some(true) {
        out.push(err(
            "`readOnlyHint` and `destructiveHint` are both true".into()
        ));
    }
    match v.method {
        Some(m) => {
            let get = m.eq_ignore_ascii_case("GET");
            if a.read_only.is_some_and(|r| r != get) {
                out.push(err(format!(
                    "`readOnlyHint: {}` disagrees with the upstream {m}",
                    a.read_only.unwrap_or_default()
                )));
            }
            if m.eq_ignore_ascii_case("DELETE") && a.destructive != Some(true) {
                out.push(err(
                    "the upstream call is a DELETE: `destructiveHint` must be true".into(),
                ));
            }
        }
        None => {
            let named_destructive = v
                .name
                .split(['_', '-'])
                .any(|w| DESTRUCTIVE_WORDS.contains(&w.to_lowercase().as_str()));
            if named_destructive && a.destructive != Some(true) {
                out.push(Finding::new(
                    "MF-ANNOT-01",
                    Severity::Warn,
                    v.name,
                    "the name says it deletes, but `destructiveHint` is not true",
                ));
            }
        }
    }
    out
}

/// An inventory row's flags must follow HTTP semantics unless the document said otherwise.
pub(super) fn inventory_op(op: &Operation) -> Vec<Finding> {
    let mut out = Vec::new();
    if op.method == "GET" && op.mutating {
        out.push(Finding::new(
            "MF-ANNOT-01",
            Severity::Error,
            &op.id,
            "a GET marked `mutating`",
        ));
    }
    if op.method == "DELETE" && !op.destructive {
        out.push(Finding::new(
            "MF-ANNOT-01",
            Severity::Error,
            &op.id,
            "a DELETE not marked `destructive`",
        ));
    }
    out
}
