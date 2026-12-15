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

mod json_ops;
mod report;
#[cfg(test)]
mod tests;
mod tool_ops;

use anyhow::{Context, Result};
use serde_json::{json, Value};

use lighttrack_core::{known_good, BenchmarkCase, ExpectedCalls, Rubric, ToolCatalog};
use lighttrack_engine::EngineConfig;

use crate::spec::ResolvedSpec;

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
}

impl Outcome {
    /// Operators that produced mutants and killed fewer than `must_kill` of them.
    pub(crate) fn blind(&self) -> Vec<&'static str> {
        self.by_operator
            .iter()
            .filter(|(_, t)| t.n > 0 && (t.killed as f64) < self.must_kill * t.n as f64 - 1e-9)
            .map(|(op, _)| *op)
            .collect()
    }

    pub(crate) fn mutants(&self) -> usize {
        self.by_operator.iter().map(|(_, t)| t.n).sum()
    }
}

/// A case's id for reports: its `id`, else its 1-based position (`#3`).
pub(crate) fn case_label(c: &BenchmarkCase, i: usize) -> String {
    c.id.clone().unwrap_or_else(|| format!("#{}", i + 1))
}

/// The rubric a mutant is scored by: the spec's deterministic, local dimensions. Model-judged and
/// `exec` dimensions are dropped — the check makes no call of any kind.
pub(crate) fn local_rubric(spec: &ResolvedSpec) -> Result<Rubric> {
    let dims: Vec<_> = spec
        .rubric
        .dimensions
        .iter()
        .filter(|d| d.kind.is_mechanical() && !d.kind.is_exec())
        .cloned()
        .collect();
    serde_json::from_value(json!({
        "name": spec.rubric.name.clone().unwrap_or_else(|| spec.name.clone()),
        "threshold": spec.rubric.threshold,
        "dimensions": dims,
    }))
    .context("building the deterministic rubric")
}

/// `(overall, pass)` for one answer under the local rubric. No model is called: the rubric holds
/// no `llm` or `grounding` dimension, so the judge runs zero samples.
fn score(rubric: &Rubric, case: &BenchmarkCase, output: &str) -> Result<(f64, bool)> {
    let o = lighttrack_engine::run_rubric_judge(
        &EngineConfig::default(),
        "none",
        "none",
        rubric,
        &case.input,
        case.expected.as_deref(),
        output,
        1,
        1,
    )
    .map_err(|e| anyhow::anyhow!("{e}"))?;
    Ok((o.overall, o.pass))
}

/// The catalog mutants draw sibling tools from: the first target that carries one.
fn catalog(spec: &ResolvedSpec) -> Option<&ToolCatalog> {
    spec.targets.iter().find_map(|t| t.tools.as_ref())
}

/// Run every enabled operator over every case.
pub(crate) fn check(spec: &ResolvedSpec) -> Result<Outcome> {
    let settings = &spec.loop_settings.mutants;
    let enabled: Vec<&'static str> = all_operators()
        .filter(|op| settings.operators.is_empty() || settings.operators.iter().any(|o| o == op))
        .collect();
    let mut out = Outcome {
        by_operator: enabled.iter().map(|op| (*op, Tally::default())).collect(),
        must_kill: settings.must_kill,
        ..Outcome::default()
    };
    let rubric = local_rubric(spec)?;
    if rubric.dimensions.is_empty() {
        out.no_checks = true;
        return Ok(out);
    }
    let cat = catalog(spec);
    let tools = tool_ops::Siblings::new(cat, &spec.cases);
    let docs: Vec<Option<Value>> = spec
        .cases
        .iter()
        .map(|c| match subject(c.expected.as_deref()) {
            Subject::Json(v) => Some(v),
            _ => None,
        })
        .collect();

    for (i, case) in spec.cases.iter().enumerate() {
        let id = case_label(case, i);
        let (good, mutants) = match subject(case.expected.as_deref()) {
            Subject::Text => {
                out.text_cases += 1;
                continue;
            }
            Subject::Tools(exp) => match known_good(&exp, cat) {
                Ok(k) => {
                    let m = tool_ops::mutants(&exp, &k, &tools, &case.input, settings.per_case);
                    (k.render(), m)
                }
                Err(why) => {
                    out.unsynthesizable.push((id, why));
                    continue;
                }
            },
            Subject::Json(doc) => {
                let m = json_ops::mutants(&doc, i, &docs, settings.per_case);
                (doc.to_string(), m)
            }
        };
        let (base, pass) = score(&rubric, case, &good)?;
        if !pass {
            out.unsynthesizable.push((
                id,
                format!(
                    "the known-good answer does not pass the rubric (overall {base:.3}): {good}"
                ),
            ));
            continue;
        }
        for m in mutants {
            let Some((_, tally)) = out.by_operator.iter_mut().find(|(op, _)| *op == m.operator)
            else {
                continue;
            };
            let (overall, mpass) = score(&rubric, case, &m.output)?;
            tally.n += 1;
            if overall + 1e-9 < base || !mpass {
                tally.killed += 1;
            } else {
                tally.survivors.push((id.clone(), m.what));
            }
        }
    }
    Ok(out)
}
