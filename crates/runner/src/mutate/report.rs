//! The `mutation` report block, the printed kill table, and the exit code — all read from one
//! [`Outcome`], so the file and the terminal cannot disagree.

use serde_json::{json, Map, Value};

use super::Outcome;
use crate::gate::{EXIT_ERROR, EXIT_NO_BASELINE};

/// Survivors kept per operator in the report; the count is always exact.
const MAX_SURVIVORS: usize = 50;
/// Survivors printed per blind operator.
const SHOWN: usize = 5;

/// 0 when every operator reaches `must_kill`; 1 when a case cannot be satisfied as written (a spec
/// error); otherwise 4 — unverified, the gate's existing meaning — for a blind operator, a rubric
/// with no deterministic dimension, or a spec with nothing to mutate.
pub(crate) fn exit_code(o: &Outcome) -> i32 {
    if !o.unsynthesizable.is_empty() {
        EXIT_ERROR
    } else if o.no_checks || o.mutants() == 0 || !o.blind().is_empty() {
        EXIT_NO_BASELINE
    } else {
        0
    }
}

/// `mutation{by_operator{op:{n,killed,survivors[]}}, blind[], unsynthesizable[]}`.
pub(crate) fn block(o: &Outcome) -> Value {
    let mut by = Map::new();
    for (op, t) in &o.by_operator {
        let survivors: Vec<Value> = t
            .survivors
            .iter()
            .take(MAX_SURVIVORS)
            .map(|(case, what)| json!({ "case": case, "mutant": what }))
            .collect();
        by.insert(
            op.to_string(),
            json!({ "n": t.n, "killed": t.killed, "survivors": survivors }),
        );
    }
    json!({
        "by_operator": by,
        "blind": o.blind(),
        "unsynthesizable": o
            .unsynthesizable
            .iter()
            .map(|(case, why)| json!({ "case": case, "reason": why }))
            .collect::<Vec<_>>(),
        "must_kill": o.must_kill,
        "text_cases": o.text_cases,
    })
}

fn verdict(o: &Outcome, op: &str, n: usize) -> &'static str {
    if n == 0 {
        "n/a"
    } else if o.blind().contains(&op) {
        "BLIND"
    } else {
        "ok"
    }
}

/// The table `lt-runner spec check` prints, ending in the one line that explains the exit code.
pub(crate) fn kill_table(o: &Outcome) -> String {
    let mut out = Vec::new();
    if o.no_checks {
        out.push(
            "spec check: the rubric has no deterministic dimension (exact, contains, regex, \
             numeric, json_valid, tool_call), so no mutant can be killed; exit 4"
                .to_string(),
        );
        return out.join("\n") + "\n";
    }
    out.push(format!(
        "{:<16} {:>7} {:>7}  verdict",
        "operator", "mutants", "killed"
    ));
    for (op, t) in &o.by_operator {
        out.push(format!(
            "{:<16} {:>7} {:>7}  {}",
            op,
            t.n,
            t.killed,
            verdict(o, op, t.n)
        ));
    }
    for (op, t) in &o.by_operator {
        if !o.blind().contains(op) {
            continue;
        }
        out.push(format!("{op}: {} survivor(s)", t.survivors.len()));
        for (case, what) in t.survivors.iter().take(SHOWN) {
            out.push(format!("  {case}: {what}"));
        }
        if t.survivors.len() > SHOWN {
            out.push(format!("  ...and {} more", t.survivors.len() - SHOWN));
        }
    }
    for (case, why) in &o.unsynthesizable {
        out.push(format!("unsatisfiable {case}: {why}"));
    }
    if o.text_cases > 0 {
        out.push(format!(
            "{} case(s) expect plain text; this build mutates tool-call and JSON cases only",
            o.text_cases
        ));
    }
    out.push(summary(o));
    out.join("\n") + "\n"
}

fn summary(o: &Outcome) -> String {
    let code = exit_code(o);
    if !o.unsynthesizable.is_empty() {
        return format!(
            "spec check: {} case(s) cannot be satisfied as written; fix them before measuring \
             sensitivity; exit {code}",
            o.unsynthesizable.len()
        );
    }
    if o.mutants() == 0 {
        return format!(
            "spec check: no tool-call or JSON case to mutate, so nothing was proven; exit {code}"
        );
    }
    let blind = o.blind();
    if blind.is_empty() {
        return format!(
            "spec check: {} mutants, every operator at or above must_kill {}; exit {code}",
            o.mutants(),
            o.must_kill
        );
    }
    format!(
        "spec blind on {}: the gate would pass those mistakes. Constrain the surviving arguments \
         (or add the missing rubric part) rather than lowering must_kill; exit {code}",
        blind.join(", ")
    )
}
