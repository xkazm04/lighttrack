//! Running the check: the deterministic rubric mutants are scored by, the synthesised known-good
//! answer of each case, and the tally per operator.

use anyhow::{Context, Result};
use serde_json::{json, Value};

use lighttrack_core::{known_good, BenchmarkCase, Rubric, ToolCatalog};
use lighttrack_engine::EngineConfig;

use super::from_run::RealRuns;
use super::siblings::Siblings;
use super::{
    all_operators, case_label, json_ops, real, subject, tool_ops, Mutant, Outcome, Subject, Tally,
};
use crate::spec::ResolvedSpec;

/// The rubric a mutant is scored by: the spec's deterministic, local dimensions. Model-judged and
/// `exec` dimensions are dropped — the check makes no call of any kind.
fn local_rubric(spec: &ResolvedSpec) -> Result<Rubric> {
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

/// The catalog mutants draw sibling tools from: the first target that carries one.
fn catalog(spec: &ResolvedSpec) -> Option<&ToolCatalog> {
    spec.targets.iter().find_map(|t| t.tools.as_ref())
}

/// What every case of one check shares.
pub(super) struct Bench<'a> {
    pub(super) cases: &'a [BenchmarkCase],
    pub(super) catalog: Option<&'a ToolCatalog>,
    pub(super) siblings: Siblings,
    /// Each case's expected JSON document, when it has one: where a swapped label comes from.
    pub(super) docs: Vec<Option<Value>>,
    pub(super) per_case: usize,
    rubric: Rubric,
    enabled: Vec<&'static str>,
}

impl<'a> Bench<'a> {
    fn new(spec: &'a ResolvedSpec) -> Result<Bench<'a>> {
        let settings = &spec.loop_settings.mutants;
        let catalog = catalog(spec);
        Ok(Bench {
            cases: &spec.cases,
            catalog,
            siblings: Siblings::new(catalog, &spec.cases),
            docs: spec
                .cases
                .iter()
                .map(|c| match subject(c.expected.as_deref()) {
                    Subject::Json(v) => Some(v),
                    _ => None,
                })
                .collect(),
            per_case: settings.per_case,
            rubric: local_rubric(spec)?,
            enabled: all_operators()
                .filter(|op| {
                    settings.operators.is_empty() || settings.operators.iter().any(|o| o == op)
                })
                .collect(),
        })
    }

    /// An empty tally per enabled operator, in report order.
    pub(super) fn tallies(&self) -> Vec<(&'static str, Tally)> {
        self.enabled
            .iter()
            .map(|op| (*op, Tally::default()))
            .collect()
    }

    /// `(overall, pass)` for one answer under the local rubric. No model is called: the rubric
    /// holds no `llm` or `grounding` dimension, so the judge runs zero samples.
    pub(super) fn score(&self, case: &BenchmarkCase, output: &str) -> Result<(f64, bool)> {
        let o = lighttrack_engine::run_rubric_judge(
            &EngineConfig::default(),
            "none",
            "none",
            &self.rubric,
            &case.input,
            case.expected.as_deref(),
            output,
            1,
            1,
        )
        .map_err(|e| anyhow::anyhow!("{e}"))?;
        Ok((o.overall, o.pass))
    }

    /// Does the rubric catch `output`, a broken form of an answer that scored `base`?
    pub(super) fn kills(&self, case: &BenchmarkCase, base: f64, output: &str) -> Result<bool> {
        let (overall, pass) = self.score(case, output)?;
        Ok(overall + 1e-9 < base || !pass)
    }

    /// Score every mutant of one answer into the enabled operators' tallies.
    pub(super) fn tally(
        &self,
        case: &BenchmarkCase,
        id: &str,
        base: f64,
        mutants: Vec<Mutant>,
        into: &mut [(&'static str, Tally)],
    ) -> Result<()> {
        for m in mutants {
            let Some((_, t)) = into.iter_mut().find(|(op, _)| *op == m.operator) else {
                continue;
            };
            let killed = self.kills(case, base, &m.output)?;
            t.count(id, m.what, killed);
        }
        Ok(())
    }
}

/// Run every enabled operator over every case's synthesised known-good answer.
pub(crate) fn check(spec: &ResolvedSpec) -> Result<Outcome> {
    check_with(spec, None)
}

/// [`check`], and the same operators over the answers `runs` passed (`--from-run`).
pub(crate) fn check_with(spec: &ResolvedSpec, runs: Option<RealRuns>) -> Result<Outcome> {
    let bench = Bench::new(spec)?;
    let mut out = Outcome {
        by_operator: bench.tallies(),
        must_kill: spec.loop_settings.mutants.must_kill,
        ..Outcome::default()
    };
    if bench.rubric.dimensions.is_empty() {
        out.no_checks = true;
        return Ok(out);
    }
    for (i, case) in spec.cases.iter().enumerate() {
        synthesised(&bench, i, case, &mut out)?;
    }
    if let Some(runs) = runs {
        let (real, satisfied) = real::check(&bench, runs)?;
        // A real answer that passes proves the case can be satisfied as written.
        out.unsynthesizable
            .retain(|(id, _)| !satisfied.contains(id));
        out.real = Some(real);
    }
    Ok(out)
}

/// Build one case's known-good answer, confirm it passes, and break it.
fn synthesised(bench: &Bench, i: usize, case: &BenchmarkCase, out: &mut Outcome) -> Result<()> {
    let id = case_label(case, i);
    let (good, mutants) = match subject(case.expected.as_deref()) {
        Subject::Text => {
            out.text_cases += 1;
            return Ok(());
        }
        Subject::Tools(exp) => match known_good(&exp, bench.catalog) {
            Ok(k) => {
                let m = tool_ops::mutants(&exp, &k, &bench.siblings, &case.input, bench.per_case);
                (k.render(), m)
            }
            Err(why) => {
                out.unsynthesizable.push((id, why));
                return Ok(());
            }
        },
        Subject::Json(doc) => {
            let at = json_ops::leaves(&doc);
            let m = json_ops::mutants(&doc, &at, i, &bench.docs, bench.per_case);
            (doc.to_string(), m)
        }
    };
    let (base, pass) = bench.score(case, &good)?;
    if !pass {
        out.unsynthesizable.push((
            id,
            format!("the known-good answer does not pass the rubric (overall {base:.3}): {good}"),
        ));
        return Ok(());
    }
    bench.tally(case, &id, base, mutants, &mut out.by_operator)
}
