//! Where a proposed case comes from: three readings of what the project already recorded.
//!
//! - `judge_vs_outcome`: a served answer the judge passed and a derived outcome label failed. The
//!   world said the answer was wrong and the judge did not notice, so the input is a case the
//!   suite is missing. The reverse (the judge failed an answer the world accepted) is collected
//!   too, and kept apart: that answer *passes* the case its input would make, so the case would
//!   prove nothing about a model — it is evidence about the judge.
//! - `replay_lost`: an event a recorded replay listed under `lost` (A/A replays excluded: their
//!   flips are the configuration's own noise).
//! - `regression`: an event already mined into the benchmark's `regression_dataset`.
//!
//! Everything here returns **event ids** and, for an outcome, the reference the world supplied.
//! No input or output text leaves this module.

use std::collections::{BTreeMap, HashMap};

use anyhow::{Context, Result};
use serde_json::Value;

use lighttrack_core::label_source::{is_outcome_labeler, labeler_for};
use lighttrack_core::rubric::DEFAULT_RUBRIC_THRESHOLD;
use lighttrack_core::{
    pair_for_calibration, Benchmark, Label, LabelSubject, OutcomePolicy, PairSpec, Rubric, Score,
};

use crate::cli::Cli;
use crate::dataset_import::enc;
use crate::http::get;

pub(crate) const JUDGE_VS_OUTCOME: &str = "judge_vs_outcome";
pub(crate) const REPLAY_LOST: &str = "replay_lost";
pub(crate) const REGRESSION: &str = "regression";
/// Entries are ordered by signal in this order: the ones with a proof first.
pub(crate) const ORDER: [&str; 3] = [JUDGE_VS_OUTCOME, REPLAY_LOST, REGRESSION];

const LABEL_PAGE: usize = 1000;
/// Enough pages for a large ledger; past it the proposal says it did not read everything.
const MAX_LABEL_PAGES: usize = 50;
const SCORE_PAGE: usize = 1000;

pub(crate) struct Ctx<'a> {
    pub(crate) cli: &'a Cli,
    pub(crate) http: &'a reqwest::blocking::Client,
    pub(crate) bench: &'a Benchmark,
    /// The bar a judge's value is cut at to call it a pass, when the caller set one. Otherwise
    /// it is the threshold of the rubric the verdicts were given under.
    pub(crate) threshold: Option<f64>,
}

/// The pass bar of a stored rubric; the default one when it cannot be read.
fn rubric_threshold(cx: &Ctx, rubric: &str) -> f64 {
    get::<Rubric>(cx.cli, cx.http, &format!("/v1/rubrics/{}", enc(rubric)))
        .map_or(DEFAULT_RUBRIC_THRESHOLD, |r| r.threshold)
}

/// One mined row: one event under one signal.
#[derive(Debug, Clone)]
pub(crate) struct Row {
    pub(crate) event: String,
    pub(crate) signal: &'static str,
    /// The policy version whose label disagreed with the judge.
    pub(crate) policy: Option<OutcomePolicy>,
    /// The reference the outcome carried (the derived label's `note`), when it carried one.
    pub(crate) reference: Option<Value>,
    pub(crate) replay: Option<String>,
}

#[derive(Debug, Default)]
pub(crate) struct Mined {
    pub(crate) rows: Vec<Row>,
    /// Judge failed, outcome passed. Reported, never proposed.
    pub(crate) reversed: Vec<Row>,
    /// Every outcome-labelled event's label, pass or fail: what a mined case's `tier` is read from.
    pub(crate) outcome_pass: BTreeMap<String, bool>,
    pub(crate) skipped: BTreeMap<String, u32>,
    pub(crate) notes: Vec<String>,
}

impl Mined {
    pub(crate) fn skip(&mut self, why: &str, n: usize) {
        if n > 0 {
            *self.skipped.entry(why.to_string()).or_insert(0) += n as u32;
        }
    }
}

fn outcome_labels(cx: &Ctx, out: &mut Mined) -> Result<Vec<Label>> {
    let mut labels: Vec<Label> = Vec::new();
    let mut cursor: Option<String> = None;
    for page in 0..MAX_LABEL_PAGES {
        let mut path = format!(
            "/v1/labels?project={}&limit={LABEL_PAGE}",
            enc(&cx.bench.project_id)
        );
        if let Some(c) = &cursor {
            path.push_str(&format!("&cursor={}", enc(c)));
        }
        let body: Value = get(cx.cli, cx.http, &path).context("reading the project's labels")?;
        let rows: Vec<Label> = serde_json::from_value(body["labels"].clone())
            .context("decoding the project's labels")?;
        labels.extend(rows.into_iter().filter(|l| is_outcome_labeler(&l.labeler)));
        cursor = body["next_cursor"].as_str().map(str::to_string);
        if cursor.is_none() {
            return Ok(labels);
        }
        if page + 1 == MAX_LABEL_PAGES {
            out.notes.push(format!(
                "only the newest {} labels were read; older outcome labels were not mined",
                LABEL_PAGE * MAX_LABEL_PAGES
            ));
        }
    }
    Ok(labels)
}

/// Mine judge-versus-outcome disagreements under the newest version of each outcome policy.
pub(crate) fn outcomes(cx: &Ctx, out: &mut Mined) -> Result<()> {
    let pid = &cx.bench.project_id;
    let listed: Value = get(
        cx.cli,
        cx.http,
        &format!("/v1/projects/{}/outcome-policies", enc(pid)),
    )
    .context("reading the project's outcome policies (drop `outcomes` from --from to skip them)")?;
    let all: Vec<OutcomePolicy> = serde_json::from_value(listed["policies"].clone())
        .context("decoding the project's outcome policies")?;
    let mut newest: BTreeMap<String, OutcomePolicy> = BTreeMap::new();
    for p in all {
        match newest.get(&p.name) {
            Some(have) if have.version >= p.version => {}
            _ => {
                newest.insert(p.name.clone(), p);
            }
        }
    }
    if newest.is_empty() {
        out.notes
            .push("the project has no outcome policy, so no case was mined from outcomes".into());
        return Ok(());
    }
    let labels = outcome_labels(cx, out)?;
    let current: Vec<String> = newest
        .values()
        .map(|p| labeler_for(&p.name, p.version))
        .collect();
    let stale = labels
        .iter()
        .filter(|l| !current.contains(&l.labeler))
        .count();
    out.skip("superseded_policy_version", stale);

    let mut scores: HashMap<String, Vec<Score>> = HashMap::new();
    for policy in newest.values() {
        let labeler = labeler_for(&policy.name, policy.version);
        let mine: Vec<Label> = labels
            .iter()
            .filter(|l| l.labeler == labeler)
            .cloned()
            .collect();
        if mine.is_empty() {
            continue;
        }
        // The verdicts an outcome is compared with are the ones given under the policy's rubric:
        // that is the judge production was watched by. A benchmark made from a spec has a rubric
        // of its own, and requiring the two to match would mean a spec never mines anything.
        let Some(rubric) = policy
            .rule
            .rubric_id
            .clone()
            .or_else(|| cx.bench.rubric_id.clone())
        else {
            out.skip("no_rubric", mine.len());
            continue;
        };
        if !scores.contains_key(&rubric) {
            let page: Vec<Score> = get(
                cx.cli,
                cx.http,
                &format!(
                    "/v1/scores?project={}&rubric_id={}&limit={SCORE_PAGE}",
                    enc(pid),
                    enc(&rubric)
                ),
            )
            .context("reading the judge's verdicts")?;
            if page.len() >= SCORE_PAGE {
                out.notes.push(format!(
                    "only the newest {SCORE_PAGE} verdicts under rubric {rubric} were read; an \
                     older disagreement was not mined"
                ));
            }
            scores.insert(rubric.clone(), page);
        }
        let mut by_event: HashMap<&str, &Label> = HashMap::new();
        for l in &mine {
            if let LabelSubject::Event(id) = &l.subject {
                let slot = by_event.entry(id.as_str()).or_insert(l);
                if l.created_at > slot.created_at {
                    *slot = l;
                }
            }
        }
        let threshold = cx
            .threshold
            .unwrap_or_else(|| rubric_threshold(cx, &rubric));
        for (ev, l) in &by_event {
            let pass = l.pass.unwrap_or(l.value >= threshold);
            out.outcome_pass.insert((*ev).to_string(), pass);
        }
        let spec = PairSpec {
            dimension: policy.rule.dimension.clone(),
            rubric_id: Some(rubric.clone()),
        };
        let paired = pair_for_calibration(&scores[&rubric], &mine, &spec);
        for ((label_value, judge_value), ev) in paired.pairs.iter().zip(&paired.subjects) {
            let Some(label) = by_event.get(ev.as_str()) else {
                continue;
            };
            let judge_pass = *judge_value >= threshold;
            let label_pass = label.pass.unwrap_or(*label_value >= threshold);
            if judge_pass == label_pass {
                continue;
            }
            let row = Row {
                event: ev.clone(),
                signal: JUDGE_VS_OUTCOME,
                policy: Some(policy.clone()),
                reference: label
                    .note
                    .as_deref()
                    .and_then(|n| serde_json::from_str(n).ok()),
                replay: None,
            };
            if judge_pass {
                out.rows.push(row);
            } else {
                out.reversed.push(row);
            }
        }
    }
    Ok(())
}
