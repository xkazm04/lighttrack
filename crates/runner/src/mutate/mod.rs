//! Mutation testing for a spec: is the rubric sensitive to the mistakes it exists to catch?
//!
//! For every case whose `expected` is a tool-call expectation or a JSON document, a known-good
//! answer is synthesised from the case alone (`lighttrack_core::known_good`), then broken one way at
//! a time by an operator. Each mutant is scored by the spec's deterministic dimensions — the
//! scorers a real run uses, so no model is ever called — and is **killed** when it scores below the
//! known-good answer. An operator whose kill rate is under `mutants.must_kill` is **blind**: the
//! gate would pass that mistake.
//!
//! A case whose known-good answer cannot be built, or does not itself pass, is **unsynthesizable**:
//! the case cannot be satisfied as written, which is a spec error before it is a sensitivity
//! question.
//!
//! `spec check --from-run` (D68) breaks the answers a real run passed the same way, in [`real`].

mod check;
mod from_run;
mod json_ops;
mod real;
#[cfg(test)]
mod real_tests;
mod report;
mod siblings;
#[cfg(test)]
mod tests;
mod tool_ops;

use serde_json::Value;

use lighttrack_core::{BenchmarkCase, ExpectedCalls};

use crate::spec::ResolvedSpec;

pub(crate) use check::check_with;
pub(crate) use from_run::fetch;
pub(crate) use report::{block, exit_code, kill_table};

/// Operators on tool-call cases, in report order. `result_perturb` (M8) is last so the existing
/// rows keep their order; it produces mutants only for lane-2 cases (result constraints).
pub(crate) const TOOL_OPERATORS: [&str; 7] = [
    "tool_swap",
    "arg_drop",
    "arg_perturb",
    "extra_call",
    "no_call",
    "spurious_call",
    "result_perturb",
];

/// Operators on JSON-document cases.
pub(crate) const JSON_OPERATORS: [&str; 2] = ["json/label_swap", "json/field_drop"];

/// Every operator a spec's `mutants.operators` may name.
pub(crate) fn all_operators() -> impl Iterator<Item = &'static str> {
    TOOL_OPERATORS.into_iter().chain(JSON_OPERATORS)
}

/// One broken answer: which operator made it, what it changed, and the answer text.
#[derive(Debug, Clone)]
pub(crate) struct Mutant {
    pub(crate) operator: &'static str,
    pub(crate) what: String,
    pub(crate) output: String,
}

/// What a case's `expected` is, as far as mutation is concerned.
pub(crate) enum Subject {
    Tools(ExpectedCalls),
    Json(Value),
    /// Plain text (or nothing): not mutated in this build.
    Text,
}

pub(crate) fn subject(expected: Option<&str>) -> Subject {
    let Some(v) = expected.and_then(|e| serde_json::from_str::<Value>(e.trim()).ok()) else {
        return Subject::Text;
    };
    if v.get("calls").is_some() {
        return match ExpectedCalls::parse(&v.to_string()) {
            Ok(e) => Subject::Tools(e),
            Err(_) => Subject::Text,
        };
    }
    match v {
        Value::Object(_) | Value::Array(_) => Subject::Json(v),
        _ => Subject::Text,
    }
}

/// One operator's tally.
#[derive(Debug, Clone, Default)]
pub(crate) struct Tally {
    pub(crate) n: usize,
    pub(crate) killed: usize,
    /// `(case id, what the surviving mutant changed)`.
    pub(crate) survivors: Vec<(String, String)>,
}

impl Tally {
    /// Count one mutant of `case`: killed, or a survivor named by what it changed.
    fn count(&mut self, case: &str, what: String, killed: bool) {
        self.n += 1;
        if killed {
            self.killed += 1;
        } else {
            self.survivors.push((case.to_string(), what));
        }
    }
}

/// The whole check's outcome.
#[derive(Debug, Clone, Default)]
pub(crate) struct Outcome {
    /// Operator → tally, for every enabled operator (an operator with no applicable case has n=0).
    pub(crate) by_operator: Vec<(&'static str, Tally)>,
    /// `(case id, why)` for cases whose known-good answer cannot be built or does not pass.
    pub(crate) unsynthesizable: Vec<(String, String)>,
    pub(crate) must_kill: f64,
    /// Cases with a text `expected`, which this build does not mutate.
    pub(crate) text_cases: usize,
    /// Set when the rubric has no deterministic dimension a mutant could be killed by.
    pub(crate) no_checks: bool,
    /// What breaking a real run's passing answers showed, under `--from-run`.
    pub(crate) real: Option<real::Real>,
}

impl Outcome {
    /// Operators that produced mutants and killed fewer than `must_kill` of them, synthesised or
    /// real: each tally is held to the bar on its own.
    pub(crate) fn blind(&self) -> Vec<&'static str> {
        let real = self.real.iter().flat_map(|r| &r.by_operator);
        let mut out: Vec<&'static str> = Vec::new();
        for (op, t) in self.by_operator.iter().chain(real) {
            if self.misses(t) && !out.contains(op) {
                out.push(*op);
            }
        }
        out
    }

    /// Did this tally fall short of `must_kill`? One with no mutants did not.
    pub(crate) fn misses(&self, t: &Tally) -> bool {
        t.n > 0 && (t.killed as f64) < self.must_kill * t.n as f64 - 1e-9
    }

    /// Mutants scored, synthesised and real.
    pub(crate) fn mutants(&self) -> usize {
        let real = self.real.iter().flat_map(|r| &r.by_operator);
        self.by_operator.iter().chain(real).map(|(_, t)| t.n).sum()
    }
}

/// The check a gated run makes beside itself, from the synthesised answers only: whether a gate is
/// blind must not depend on what a model said that day. `None`, with the reason on stderr, when the
/// spec cannot be checked.
pub(crate) fn beside_gate(spec: &ResolvedSpec) -> Option<Outcome> {
    check_with(spec, None)
        .map_err(|e| eprintln!("gate: mutation check skipped ({e:#})"))
        .ok()
}

/// The operators that make a pass of this spec unverified: the blind ones, when the spec states the
/// bar it is held to (`mutants:`).
pub(crate) fn gated_blind(spec: &ResolvedSpec, o: &Outcome) -> Vec<&'static str> {
    if spec.loop_settings.mutants.declared {
        o.blind()
    } else {
        Vec::new()
    }
}

/// A case's id for reports: its `id`, else its 1-based position (`#3`).
pub(crate) fn case_label(c: &BenchmarkCase, i: usize) -> String {
    c.id.clone().unwrap_or_else(|| format!("#{}", i + 1))
}
