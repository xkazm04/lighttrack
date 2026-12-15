//! Breaking the answers a real run passed (`spec check --from-run`, D68).
//!
//! A synthesised answer holds only what its case names. A real one holds what a model actually sent,
//! so it can show two things synthesis cannot: that a case with no synthesisable answer is
//! satisfiable after all, and which arguments models send that no case looks at.
//!
//! An answer is broken only after it passes the spec **as it stands now**; every other one is
//! counted by the reason it was left out.

use std::collections::{BTreeMap, BTreeSet};

use anyhow::Result;
use serde_json::Value;

use lighttrack_core::{known_good, CandidateCalls};

use super::check::Bench;
use super::from_run::{RealAnswer, RealRuns};
use super::{case_label, json_ops, subject, tool_ops, Mutant, Subject, Tally};

/// Why an answer was not broken.
pub(super) const NOT_PASSED: &str = "did not pass in the run";
pub(super) const NOT_STORED: &str = "answer not stored";
pub(super) const TRUNCATED: &str = "stored answer was cut";
pub(super) const CASE_GONE: &str = "case is no longer in the spec";
pub(super) const FAILS_NOW: &str = "does not pass the spec as it stands now";
pub(super) const PLAIN_TEXT: &str = "case expects plain text";

/// What breaking a run's passing answers showed.
#[derive(Debug, Clone, Default)]
pub(crate) struct Real {
    pub(crate) runs: Vec<String>,
    /// Distinct answers broken.
    pub(crate) answers: usize,
    /// Answers that add nothing: the same calls as the synthesised answer, or as another run's.
    pub(crate) duplicates: usize,
    /// Reason → how many answers it left out.
    pub(crate) skipped: BTreeMap<&'static str, usize>,
    pub(crate) by_operator: Vec<(&'static str, Tally)>,
    /// `tool.arg` (or a JSON Pointer) an answer sent that its case does not check → the cases.
    pub(crate) unchecked: BTreeMap<String, BTreeSet<String>>,
}

impl Real {
    /// Did any real answer say anything about this spec?
    pub(crate) fn usable(&self) -> bool {
        self.answers + self.duplicates > 0
    }
}

/// One answer ready to break.
struct Base {
    /// What identifies it: the same key twice is the same evidence twice.
    key: Value,
    text: String,
    mutants: Vec<Mutant>,
    /// `(tool.arg or pointer, the answer with that value changed)`.
    unlisted: Vec<(String, String)>,
}

/// Break every usable answer. Also returns the cases a real answer proved satisfiable.
pub(super) fn check(bench: &Bench, runs: RealRuns) -> Result<(Real, BTreeSet<String>)> {
    let mut out = Real {
        runs: runs.ids,
        skipped: runs.skipped,
        by_operator: bench.tallies(),
        ..Real::default()
    };
    let mut satisfied = BTreeSet::new();
    let mut seen: BTreeSet<(usize, String)> = BTreeSet::new();
    for a in &runs.answers {
        let case = &bench.cases[a.case];
        if matches!(subject(case.expected.as_deref()), Subject::Text) {
            *out.skipped.entry(PLAIN_TEXT).or_default() += 1;
            continue;
        }
        let Some((base, score)) = passing(bench, a)? else {
            *out.skipped.entry(FAILS_NOW).or_default() += 1;
            continue;
        };
        let id = case_label(case, a.case);
        satisfied.insert(id.clone());
        let known = synthesised_key(bench, a.case).as_ref() == Some(&base.key);
        if known || !seen.insert((a.case, base.key.to_string())) {
            out.duplicates += 1;
            continue;
        }
        out.answers += 1;
        bench.tally(case, &id, score, base.mutants, &mut out.by_operator)?;
        for (arg, broken) in base.unlisted {
            if !bench.kills(case, score, &broken)? {
                out.unchecked.entry(arg).or_default().insert(id.clone());
            }
        }
    }
    Ok((out, satisfied))
}

/// The answer as a base to break, with its score, when it passes both as given and once reduced to
/// the calls the case checks.
fn passing(bench: &Bench, a: &RealAnswer) -> Result<Option<(Base, f64)>> {
    let case = &bench.cases[a.case];
    if !bench.score(case, &a.text)?.1 {
        return Ok(None);
    }
    let Some(base) = base(bench, a) else {
        return Ok(None);
    };
    let (score, pass) = bench.score(case, &base.text)?;
    Ok(pass.then_some((base, score)))
}

/// `None` when the answer does not read as what the case expects.
fn base(bench: &Bench, a: &RealAnswer) -> Option<Base> {
    let case = &bench.cases[a.case];
    match subject(case.expected.as_deref()) {
        Subject::Text => None,
        Subject::Tools(exp) => {
            let cand = tool_ops::matched_only(&exp, &CandidateCalls::parse(&a.text).ok()?);
            let sib = &bench.siblings;
            Some(Base {
                key: serde_json::to_value(&cand.tool_calls).ok()?,
                text: cand.render(),
                mutants: tool_ops::mutants(&exp, &cand, sib, &case.input, bench.per_case),
                unlisted: tool_ops::unlisted(&exp, &cand),
            })
        }
        Subject::Json(want) => {
            let doc: Value = serde_json::from_str(a.text.trim()).ok()?;
            let (known, extra): (Vec<String>, Vec<String>) = json_ops::leaves(&doc)
                .into_iter()
                .partition(|p| want.pointer(p).is_some());
            let swap = |p: String| {
                let m = json_ops::swap(&doc, &p, a.case, &bench.docs)?;
                Some((p, m.output))
            };
            Some(Base {
                mutants: json_ops::mutants(&doc, &known, a.case, &bench.docs, bench.per_case),
                unlisted: extra.into_iter().filter_map(swap).collect(),
                text: doc.to_string(),
                key: doc,
            })
        }
    }
}

/// The key the case's synthesised answer would have, when one can be built.
fn synthesised_key(bench: &Bench, case: usize) -> Option<Value> {
    match subject(bench.cases[case].expected.as_deref()) {
        Subject::Tools(exp) => {
            let k = known_good(&exp, bench.catalog).ok()?;
            serde_json::to_value(&k.tool_calls).ok()
        }
        Subject::Json(v) => Some(v),
        Subject::Text => None,
    }
}
