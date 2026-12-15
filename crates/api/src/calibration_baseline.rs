//! What a rule with no model scores on the pairs a server-side calibration just measured.
//!
//! The arithmetic is [`lighttrack_core::rule_baseline`]; this module finds what the rules can read.
//! A `check:*` rule reads a mechanical dimension the judge's own verdict already carries. An
//! `expected:*` rule needs the case's expected value (in the benchmark) and the answer that was
//! judged (kept on the verdict), so it exists for benchmark cells only.
//!
//! The baseline qualifies a κ that is already computed, so nothing here can fail the calibration:
//! a lookup that errors costs the rules that needed it, with a warning in the log.

use std::collections::{HashMap, HashSet};

use lighttrack_core::rule_baseline::CHECK_PREFIX;
use lighttrack_core::{
    best_rule_baseline, expected_rules, BaselineRow, BenchmarkCase, IntervalPair, LabelSession,
    Paired, RuleBaseline, Score, Strata,
};

use crate::error::ApiError;
use crate::label_sessions_queue::judge_value;
use crate::label_sessions_result::Progress;
use crate::state::{spawn_db, AppState};

/// What one calibration measured, as far as a rule needs to know it.
pub(crate) struct Measured<'a> {
    pub(crate) project: &'a str,
    pub(crate) rubric_id: Option<&'a str>,
    /// The dimension calibrated. Never one of its own rules.
    pub(crate) dimension: Option<&'a str>,
    /// The pass line both sides were binarized at; a check passes at the same one.
    pub(crate) threshold: f64,
    /// `run_id -> benchmark_id`, for the verdicts that are benchmark cells.
    pub(crate) owners: &'a HashMap<String, String>,
    /// The population the pairs were drawn from, when a label session sampled them.
    pub(crate) strata: Option<&'a Strata>,
}

/// Each pair of a computation beside the verdict it came from. `pairs` is in `paired`'s order.
pub(crate) fn cells<'a>(
    pairs: &'a [IntervalPair],
    paired: &Paired,
    scores: &'a [Score],
) -> Vec<(&'a IntervalPair, &'a Score)> {
    let by_id: HashMap<&str, &Score> = scores.iter().map(|s| (s.id.as_str(), s)).collect();
    pairs
        .iter()
        .zip(&paired.anchors)
        .filter_map(|(pair, a)| Some((pair, *by_id.get(a.score_id.as_str())?)))
        .collect()
}

/// The best rule over `cells`, each a pair beside the verdict it came from.
pub(crate) async fn measure(
    st: &AppState,
    of: &Measured<'_>,
    cells: &[(&IntervalPair, &Score)],
) -> Option<RuleBaseline> {
    let checks = or_none(mechanical(st, of).await, "rubric");
    let cases = or_none(cases(st, of, cells).await, "benchmark cases");
    let rows: Vec<BaselineRow> = cells
        .iter()
        .map(|(pair, score)| BaselineRow {
            subject: pair.subject.clone(),
            cluster: pair.cluster.clone(),
            human_pass: pair.human_pass,
            judge_pass: pair.judge_pass,
            rules: rules(score, &checks, &cases, of),
        })
        .collect();
    best_rule_baseline(&rows, of.strata)
}

/// The baseline of a finished label session.
///
/// A session draws its queue by the judge's own verdict and reweights κ to the population, so the
/// rule is weighted the same way: the two figures sit beside the record's κ and agree with it.
pub(crate) async fn for_session(
    st: &AppState,
    s: &LabelSession,
    p: &Progress,
) -> Option<RuleBaseline> {
    let cells: Vec<(&IntervalPair, &Score)> = p
        .pairs
        .iter()
        .filter_map(|x| Some((x, p.scores.get(x.subject.strip_prefix("score:")?)?)))
        .collect();
    let owners: HashMap<String, String> = cells
        .iter()
        .filter_map(|(_, score)| Some((score.run_id.clone()?, s.benchmark_id.clone())))
        .collect();
    let of = Measured {
        project: &s.project_id,
        rubric_id: s.rubric_id.as_deref(),
        dimension: s.dimension.as_deref(),
        threshold: s.threshold,
        owners: &owners,
        strata: Some(&s.strata),
    };
    measure(st, &of, &cells).await
}

fn or_none<T: Default>(found: Result<T, ApiError>, what: &str) -> T {
    found.unwrap_or_else(|error| {
        tracing::warn!(%error, what, "no-model baseline: lookup failed, its rules are left out");
        T::default()
    })
}

/// The stored rubric's mechanical dimensions, except the one being calibrated. `grounding` is not
/// one: a model extracts its claims, so it is no rule without a model.
async fn mechanical(st: &AppState, of: &Measured<'_>) -> Result<Vec<String>, ApiError> {
    let Some(rid) = of.rubric_id.map(str::to_string) else {
        return Ok(Vec::new());
    };
    let (store, pid) = (st.store.clone(), of.project.to_string());
    let rubric = spawn_db(move || store.get_rubric(Some(pid.as_str()).into(), &rid)).await?;
    Ok(rubric
        .map(|r| r.dimensions)
        .unwrap_or_default()
        .into_iter()
        .filter(|d| d.kind.is_mechanical() && Some(d.key.as_str()) != of.dimension)
        .map(|d| d.key)
        .collect())
}

/// The cases of every benchmark a cell belongs to, read once each.
async fn cases(
    st: &AppState,
    of: &Measured<'_>,
    cells: &[(&IntervalPair, &Score)],
) -> Result<HashMap<String, Vec<BenchmarkCase>>, ApiError> {
    let wanted: HashSet<String> = cells
        .iter()
        .filter(|(_, s)| answer(s).is_some() && s.case_index.is_some())
        .filter_map(|(_, s)| of.owners.get(s.run_id.as_ref()?).cloned())
        .collect();
    if wanted.is_empty() {
        return Ok(HashMap::new());
    }
    let (store, pid) = (st.store.clone(), of.project.to_string());
    spawn_db(move || {
        let mut out = HashMap::new();
        for id in wanted {
            if let Some(b) = store.get_benchmark(Some(pid.as_str()).into(), &id)? {
                out.insert(id, b.dataset);
            }
        }
        Ok(out)
    })
    .await
}

/// The whole answer a verdict judged. A truncated one could miss the expected value it held.
fn answer(s: &Score) -> Option<&str> {
    let c = s.detail.as_ref()?.candidate.as_ref()?;
    (!c.truncated).then_some(c.text.as_str())
}

fn rules(
    s: &Score,
    checks: &[String],
    cases: &HashMap<String, Vec<BenchmarkCase>>,
    of: &Measured<'_>,
) -> Vec<(String, bool)> {
    // Checks first: on a tie the rule listed first is the one reported.
    let mut out: Vec<(String, bool)> = checks
        .iter()
        .filter_map(|k| {
            let v = judge_value(s, Some(k))?;
            Some((format!("{CHECK_PREFIX}{k}"), v >= of.threshold))
        })
        .collect();
    let expected = || {
        let bench = of.owners.get(s.run_id.as_ref()?)?;
        // `case_index` is 1-based.
        let i = usize::try_from(s.case_index?.checked_sub(1)?).ok()?;
        cases.get(bench)?.get(i)?.expected.as_deref()
    };
    if let (Some(want), Some(text)) = (expected(), answer(s)) {
        out.extend(expected_rules(want, text));
    }
    out
}

#[cfg(test)]
#[path = "tests_calibration_baseline.rs"]
mod tests;
