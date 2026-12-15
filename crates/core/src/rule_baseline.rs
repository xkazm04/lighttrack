//! What a rule with no model in it scores on the labels a judge is calibrated against.
//!
//! κ says the judge agrees with people. It does not say the judge is what agrees. LightTrack shows a
//! judge the case's expected answer, and when the human label overlaps that answer a judge reaches a
//! high κ by copying: in Lab #2 one scored 0.80 with the answer in view and 0.43 without it, while
//! "the answer names the expected kind" scored 0.81 with no model at all. So every calibration also
//! scores the best of a small, fixed family of rules on the same pairs, and says when the judge is
//! no better, or not yet shown to be.
//!
//! This qualifies trust and never decides it. A judge that only matches a rule still agrees with
//! people, so a gate reading it is not wrong; what is unproven is that the judge adds anything.
//!
//! Picking the best of several rules flatters the rule slightly. That is the cautious direction here,
//! and the family is kept small so it stays slight.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::calibration_trust::MIN_TRUST_N;
use crate::kappa_interval::{quantile, resamples_for, Counts, SplitMix64, Strata};

/// Prefix of a rule that reads one mechanical rubric dimension: `check:<dimension key>`.
pub const CHECK_PREFIX: &str = "check:";
/// Prefix of a rule that compares the answer with the case's expected value.
pub const EXPECTED_PREFIX: &str = "expected:";

/// The best rule found for one calibration, beside the judge on exactly the same pairs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct RuleBaseline {
    /// `check:<dimension>`, `expected:equal`, `expected:json_value` or `expected:contained`.
    pub rule: String,
    /// The rule's κ against the human labels.
    pub kappa: f64,
    /// The judge's κ over the same pairs. Differs from the record's own κ only when the rule could
    /// not be scored on every pair.
    pub judge_kappa: f64,
    /// 95% interval of `judge_kappa - kappa`, resampled by case. Absent when it could not be formed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lo: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hi: Option<f64>,
    /// Pairs both were scored on.
    pub n: u32,
}

/// Where the judge stands against the rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum BaselineStanding {
    /// The rule scores at least as high as the judge.
    NoBetter,
    /// The judge is ahead, by no more than resampling the labels would move it.
    NotShown,
    /// The judge is ahead and the whole interval says so.
    Beaten,
}

impl BaselineStanding {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NoBetter => "no_better",
            Self::NotShown => "not_shown",
            Self::Beaten => "beaten",
        }
    }
}

impl RuleBaseline {
    pub fn standing(&self) -> BaselineStanding {
        if self.kappa >= self.judge_kappa {
            BaselineStanding::NoBetter
        } else if self.lo.is_some_and(|lo| lo > 0.0) {
            BaselineStanding::Beaten
        } else {
            BaselineStanding::NotShown
        }
    }

    /// The rule in words: "the `kind` check alone", "finding the expected value in the answer".
    pub fn rule_text(&self) -> String {
        if let Some(dim) = self.rule.strip_prefix(CHECK_PREFIX) {
            return format!("the `{dim}` check alone");
        }
        match self.rule.as_str() {
            "expected:equal" => "comparing the answer with the expected value".into(),
            "expected:json_value" => "finding the expected value among the answer's fields".into(),
            "expected:contained" => "finding the expected value in the answer's text".into(),
            other => format!("the rule `{other}`"),
        }
    }

    /// The one sentence every surface prints, or `None` when the judge has beaten the rule.
    /// `expected_hidden` is the rubric's `hide_expected`, `None` when the rubric is not known.
    pub fn message(&self, expected_hidden: Option<bool>) -> Option<String> {
        let rule = self.rule_text();
        let (j, k, n) = (self.judge_kappa, self.kappa, self.n);
        let mut m = match self.standing() {
            BaselineStanding::Beaten => return None,
            BaselineStanding::NoBetter => format!(
                "No better than a rule: {rule}, with no model, scores \u{3ba} {k:.2} against the \
                 judge's {j:.2} on the same {n} pairs."
            ),
            BaselineStanding::NotShown => {
                let range = match (self.lo, self.hi) {
                    (Some(lo), Some(hi)) => format!(" (difference {lo:+.2} to {hi:+.2})"),
                    _ => String::new(),
                };
                format!(
                    "Not shown to beat a rule yet: the judge scores \u{3ba} {j:.2} and {rule}, with no \
                     model, {k:.2} on the same {n} pairs{range}. More labels would tell them apart."
                )
            }
        };
        if expected_hidden == Some(false) {
            m.push_str(
                " A judge is shown the case's expected answer when there is one; set `hide_expected` on \
                 a new rubric version to measure it without.",
            );
        }
        Some(m)
    }

    /// Why a client-sent baseline over a calibration of `n` pairs cannot be stored, or `None`.
    pub fn refusal(&self, n: u32) -> Option<String> {
        let unit = |v: f64| v.is_finite() && (-1.0..=1.0).contains(&v);
        if self.rule.trim().is_empty() || self.rule.chars().count() > 200 {
            return Some("baseline.rule must be 1 to 200 characters".into());
        }
        if !unit(self.kappa) || !unit(self.judge_kappa) {
            return Some("baseline.kappa and baseline.judge_kappa must be within -1..=1".into());
        }
        if self.n == 0 || self.n > n {
            return Some(format!(
                "baseline.n must be within 1..=n ({n}); got {}",
                self.n
            ));
        }
        match (self.lo, self.hi) {
            (None, None) => None,
            // A difference of two kappas.
            (Some(lo), Some(hi)) if lo <= hi && lo >= -2.0 && hi <= 2.0 => None,
            _ => Some("baseline.lo and baseline.hi go together, with -2 <= lo <= hi <= 2".into()),
        }
    }
}

fn norm(s: &str) -> String {
    s.trim().to_lowercase()
}

/// The first JSON object or array in a model's answer, which may be fenced or wrapped in prose.
fn json_in(text: &str) -> Option<Value> {
    text.char_indices()
        .filter(|(_, c)| matches!(c, '{' | '['))
        .take(8)
        .find_map(|(i, _)| {
            serde_json::Deserializer::from_str(&text[i..])
                .into_iter::<Value>()
                .next()?
                .ok()
        })
}

fn has_leaf(v: &Value, want: &str) -> bool {
    match v {
        Value::Object(o) => o.values().any(|x| has_leaf(x, want)),
        Value::Array(a) => a.iter().any(|x| has_leaf(x, want)),
        Value::String(s) => norm(s) == want,
        Value::Null => false,
        scalar => norm(&scalar.to_string()) == want,
    }
}

/// What each expected-value rule says about one answer. Empty when there is no expected value.
pub fn expected_rules(expected: &str, output: &str) -> Vec<(String, bool)> {
    let want = norm(expected);
    if want.is_empty() {
        return Vec::new();
    }
    let parsed = |s: &str| serde_json::from_str::<Value>(s.trim()).ok();
    let equal = norm(output) == want
        || matches!((parsed(expected), parsed(output)), (Some(a), Some(b)) if a == b);
    let rule = |name: &str, hit: bool| (format!("{EXPECTED_PREFIX}{name}"), hit);
    vec![
        rule("equal", equal),
        rule(
            "json_value",
            json_in(output).is_some_and(|v| has_leaf(&v, &want)),
        ),
        rule("contained", norm(output).contains(&want)),
    ]
}

/// One labelled verdict with what every rule said about the same answer. A rule absent from `rules`
/// could not be scored here (the check was voided, the case has no expected value).
#[derive(Debug, Clone, Default)]
pub struct BaselineRow {
    /// Seeds the generator, so the same pairs give the same interval.
    pub subject: String,
    /// The case: what is resampled together.
    pub cluster: String,
    pub human_pass: bool,
    pub judge_pass: bool,
    pub rules: Vec<(String, bool)>,
}

/// The judge's counts over some rows, and one rule's counts split by the judge's own verdict: a
/// label session samples by that verdict, so a row's weight follows it and not the rule's.
#[derive(Clone, Copy, Default)]
struct Tally {
    judge: Counts,
    rule_where_judge_passed: Counts,
    rule_where_judge_failed: Counts,
}

impl Tally {
    fn add(&mut self, r: &BaselineRow, rule_pass: bool) {
        self.judge.add(r.judge_pass, r.human_pass);
        if r.judge_pass {
            &mut self.rule_where_judge_passed
        } else {
            &mut self.rule_where_judge_failed
        }
        .add(rule_pass, r.human_pass);
    }

    fn merge(&mut self, o: &Tally) {
        self.judge.merge(&o.judge);
        self.rule_where_judge_passed
            .merge(&o.rule_where_judge_passed);
        self.rule_where_judge_failed
            .merge(&o.rule_where_judge_failed);
    }

    /// `(judge kappa, rule kappa)`, both at the population's weights when `strata` is given.
    fn kappas(&self, strata: Option<&Strata>) -> Option<(f64, f64)> {
        let (pass, fail) = self.judge.weights(strata)?;
        let rule = self
            .rule_where_judge_passed
            .scaled(pass)
            .plus(&self.rule_where_judge_failed.scaled(fail));
        Some((self.judge.table(strata)?.kappa()?, rule.kappa()?))
    }
}

/// The rows one rule could be scored on, with what it said.
type Scored<'a> = Vec<(&'a BaselineRow, bool)>;

/// The best rule on these rows, with the judge measured on the same ones. `strata` is the population
/// a label session drew them from, split by the judge's verdict: both κ are then the population's,
/// like the session's own.
///
/// `None` below [`MIN_TRUST_N`] rows (trust is already withheld for sample size, and a comparison
/// would only add noise) and when no rule agrees with people better than chance.
pub fn best_rule_baseline(rows: &[BaselineRow], strata: Option<&Strata>) -> Option<RuleBaseline> {
    let mut by_rule: BTreeMap<&str, (usize, Scored)> = BTreeMap::new();
    for r in rows {
        for (i, (name, pass)) in r.rules.iter().enumerate() {
            let slot = by_rule.entry(name).or_insert_with(|| (i, Vec::new()));
            slot.1.push((r, *pass));
        }
    }
    let mut best: Option<(RuleBaseline, usize, Scored)> = None;
    for (name, (order, scored)) in by_rule {
        if (scored.len() as u32) < MIN_TRUST_N {
            continue;
        }
        let mut all = Tally::default();
        scored.iter().for_each(|(r, p)| all.add(r, *p));
        let Some((judge_kappa, kappa)) = all.kappas(strata) else {
            continue;
        };
        if kappa <= 0.0 {
            continue;
        }
        // On a tie the rule listed first wins: a named check says more than a text search.
        let better = best.as_ref().is_none_or(|(b, o, _)| {
            kappa > b.kappa + 1e-12 || (kappa > b.kappa - 1e-12 && order < *o)
        });
        if better {
            let found = RuleBaseline {
                rule: name.to_string(),
                kappa,
                judge_kappa,
                lo: None,
                hi: None,
                n: scored.len() as u32,
            };
            best = Some((found, order, scored));
        }
    }
    let (mut found, _, scored) = best?;
    if let Some((lo, hi)) = difference_interval(&found.rule, &scored, strata) {
        (found.lo, found.hi) = (Some(lo), Some(hi));
    }
    Some(found)
}

/// 95% interval of judge κ minus rule κ: both are recomputed on the same resampled cases, so what
/// they share cancels.
fn difference_interval(
    rule: &str,
    scored: &[(&BaselineRow, bool)],
    strata: Option<&Strata>,
) -> Option<(f64, f64)> {
    let mut clusters: BTreeMap<&str, Tally> = BTreeMap::new();
    for (r, p) in scored {
        clusters.entry(r.cluster.as_str()).or_default().add(r, *p);
    }
    let clusters: Vec<Tally> = clusters.into_values().collect();
    if clusters.len() < 2 {
        return None;
    }
    let mut ids: Vec<&str> = scored.iter().map(|(r, _)| r.subject.as_str()).collect();
    ids.sort_unstable();
    let mut rng = SplitMix64::seeded(ids.into_iter().chain([rule]));
    let rounds = resamples_for(scored.len());
    let mut diffs: Vec<f64> = Vec::with_capacity(rounds);
    for _ in 0..rounds {
        let mut sum = Tally::default();
        for _ in 0..clusters.len() {
            sum.merge(&clusters[rng.below(clusters.len())]);
        }
        if let Some((j, k)) = sum.kappas(strata) {
            diffs.push(j - k);
        }
    }
    if diffs.len() * 2 < rounds {
        return None;
    }
    diffs.sort_by(f64::total_cmp);
    Some((quantile(&diffs, 0.025), quantile(&diffs, 0.975)))
}

#[cfg(test)]
#[path = "rule_baseline_tests.rs"]
mod tests;
