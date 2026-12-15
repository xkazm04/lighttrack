//! The `mutation` report block, the printed kill table, and the exit code — all read from one
//! [`Outcome`], so the file and the terminal cannot disagree.

use serde_json::{json, Map, Value};

use super::real::Real;
use super::{Outcome, Tally};
use crate::gate::{EXIT_ERROR, EXIT_NO_BASELINE};

/// Survivors kept per operator in the report; the count is always exact.
const MAX_SURVIVORS: usize = 50;
/// Survivors printed per blind operator.
const SHOWN: usize = 5;

/// 0 when every operator reaches `must_kill`; 1 when a case cannot be satisfied as written (a spec
/// error); otherwise 4 — unverified, the gate's existing meaning — for a blind operator, a rubric
/// with no deterministic dimension, a spec with nothing to mutate, or a `--from-run` run with no
/// answer to break.
pub(crate) fn exit_code(o: &Outcome) -> i32 {
    if !o.unsynthesizable.is_empty() {
        EXIT_ERROR
    } else if o.no_checks || o.mutants() == 0 || unusable(o) || !o.blind().is_empty() {
        EXIT_NO_BASELINE
    } else {
        0
    }
}

/// `--from-run` was asked for and no real answer could be used: the question it asks has no answer.
fn unusable(o: &Outcome) -> bool {
    o.real.as_ref().is_some_and(|r| !r.usable())
}

fn tallies(by_operator: &[(&'static str, Tally)]) -> Map<String, Value> {
    let mut by = Map::new();
    for (op, t) in by_operator {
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
    by
}

/// `from_run{runs[], answers, duplicates, skipped{reason:n}, by_operator{}, unchecked[]}`.
fn real_block(r: &Real) -> Value {
    let unchecked = r.unchecked.iter();
    json!({
        "runs": r.runs,
        "answers": r.answers,
        "duplicates": r.duplicates,
        "skipped": r.skipped,
        "by_operator": tallies(&r.by_operator),
        "unchecked": unchecked
            .map(|(arg, cases)| json!({ "arg": arg, "cases": cases }))
            .collect::<Vec<_>>(),
    })
}

/// `mutation{by_operator{op:{n,killed,survivors[]}}, blind[], unsynthesizable[]}`, with `from_run`
/// beside them under `--from-run`.
pub(crate) fn block(o: &Outcome) -> Value {
    let mut b = json!({
        "by_operator": tallies(&o.by_operator),
        "blind": o.blind(),
        "unsynthesizable": o
            .unsynthesizable
            .iter()
            .map(|(case, why)| json!({ "case": case, "reason": why }))
            .collect::<Vec<_>>(),
        "must_kill": o.must_kill,
        "text_cases": o.text_cases,
    });
    if let Some(r) = &o.real {
        b["from_run"] = real_block(r);
    }
    b
}

fn verdict(o: &Outcome, t: &Tally) -> &'static str {
    if t.n == 0 {
        "n/a"
    } else if o.misses(t) {
        "BLIND"
    } else {
        "ok"
    }
}

/// One table: a row per operator, then the survivors of each blind one.
fn rows(o: &Outcome, by_operator: &[(&'static str, Tally)], out: &mut Vec<String>) {
    out.push(format!(
        "{:<16} {:>7} {:>7}  verdict",
        "operator", "mutants", "killed"
    ));
    for (op, t) in by_operator {
        let v = verdict(o, t);
        out.push(format!("{op:<16} {:>7} {:>7}  {v}", t.n, t.killed));
    }
    for (op, t) in by_operator.iter().filter(|(_, t)| o.misses(t)) {
        out.push(format!("{op}: {} survivor(s)", t.survivors.len()));
        for (case, what) in t.survivors.iter().take(SHOWN) {
            out.push(format!("  {case}: {what}"));
        }
        if t.survivors.len() > SHOWN {
            out.push(format!("  ...and {} more", t.survivors.len() - SHOWN));
        }
    }
}

/// What the run's own answers showed.
fn real_lines(o: &Outcome, r: &Real, out: &mut Vec<String>) {
    let same = match r.duplicates {
        0 => String::new(),
        n => format!(", {n} with nothing new"),
    };
    out.push(String::new());
    out.push(format!(
        "from run {}: {} passing answer(s) broken{same}",
        r.runs.join(", "),
        r.answers
    ));
    for (why, n) in &r.skipped {
        out.push(format!("  {n} left out: {why}"));
    }
    if r.answers > 0 {
        rows(o, &r.by_operator, out);
    }
    for (arg, cases) in &r.unchecked {
        let named: Vec<&str> = cases.iter().take(SHOWN).map(String::as_str).collect();
        let more = match cases.len().saturating_sub(SHOWN) {
            0 => String::new(),
            n => format!(" and {n} more"),
        };
        out.push(format!(
            "unchecked {arg}: sent in {}{more}; any value passes there",
            named.join(", ")
        ));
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
    rows(o, &o.by_operator, &mut out);
    if let Some(r) = &o.real {
        real_lines(o, r, &mut out);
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
    if blind.is_empty() && unusable(o) {
        return format!(
            "spec check: no answer in the run could be broken, so --from-run proved nothing; \
             exit {code}"
        );
    }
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
