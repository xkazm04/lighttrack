//! Reading a finished run's answers from the API for `spec check --from-run`: its case results
//! (`GET /v1/scores?run=`) carry what the target said (`detail.candidate`), and its run report
//! carries the case ids that say which case of the spec each one answers.

use std::collections::BTreeMap;

use anyhow::{bail, Context, Result};

use lighttrack_core::{Benchmark, BenchmarkRun, Score};

use super::real::{CASE_GONE, NOT_PASSED, NOT_STORED, TRUNCATED};
use crate::cli::Cli;
use crate::dataset_import::enc;
use crate::http::get;
use crate::spec::ResolvedSpec;

/// One stored answer that passed, and the case (an index into the spec's list) it answers.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct RealAnswer {
    pub(crate) case: usize,
    pub(crate) text: String,
}

/// The passing answers of the runs named, and how many results were left out, by reason.
#[derive(Debug, Clone, Default)]
pub(crate) struct RealRuns {
    pub(crate) ids: Vec<String>,
    pub(crate) answers: Vec<RealAnswer>,
    pub(crate) skipped: BTreeMap<&'static str, usize>,
}

/// Read every run in `ids`. A run that does not exist, or is another benchmark's, is refused.
pub(crate) fn fetch(
    cli: &Cli,
    http: &reqwest::blocking::Client,
    spec: &ResolvedSpec,
    ids: &[String],
) -> Result<RealRuns> {
    let mut out = RealRuns::default();
    for id in ids {
        let scores: Vec<Score> = get(cli, http, &format!("/v1/scores?run={}", enc(id)))
            .with_context(|| format!("reading the case results of run {id}"))?;
        let Some(project) = scores.first().map(|s| s.project_id.clone()) else {
            bail!("run {id} has no case results on this server (no such run, or none stored)");
        };
        let run = find(cli, http, spec, &project, id)?;
        out.collect(spec, &run, &scores);
        out.ids.push(id.clone());
    }
    Ok(out)
}

/// The run's row, from the project's benchmarks of the spec's name.
fn find(
    cli: &Cli,
    http: &reqwest::blocking::Client,
    spec: &ResolvedSpec,
    project: &str,
    id: &str,
) -> Result<BenchmarkRun> {
    let path = format!("/v1/projects/{}/benchmarks", enc(project));
    let benches: Vec<Benchmark> =
        get(cli, http, &path).context("listing the project's benchmarks")?;
    for b in benches.iter().filter(|b| b.name == spec.name) {
        let path = format!("/v1/benchmarks/{}/runs", enc(&b.id));
        let runs: Vec<BenchmarkRun> = get(cli, http, &path)
            .with_context(|| format!("listing the runs of benchmark {}", b.id))?;
        if let Some(r) = runs.into_iter().find(|r| r.id == id) {
            return Ok(r);
        }
    }
    bail!(
        "run {id} is not a run of '{}' in project {project}, so its answers were given to other \
         cases",
        spec.name
    )
}

impl RealRuns {
    /// Sort one run's case results into passing answers and reasons.
    pub(super) fn collect(&mut self, spec: &ResolvedSpec, run: &BenchmarkRun, scores: &[Score]) {
        // Case ids the run logged, by its 1-based position: the spec's list may have moved since.
        let ids: BTreeMap<u64, &str> = run.report["cases"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|c| Some((c["case"].as_u64()?, c["id"].as_str()?)))
            .collect();
        for s in scores {
            let Some(at) = s.case_index.filter(|i| *i > 0) else {
                continue;
            };
            let case = match ids.get(&u64::from(at)) {
                Some(id) => spec.cases.iter().position(|c| c.id.as_deref() == Some(id)),
                None => Some(at as usize - 1).filter(|i| *i < spec.cases.len()),
            };
            let stored = s.detail.as_ref().and_then(|d| d.candidate.as_ref());
            let left_out = match (case, stored) {
                (None, _) => CASE_GONE,
                _ if s.pass != Some(true) => NOT_PASSED,
                (_, None) => NOT_STORED,
                (_, Some(c)) if c.truncated => TRUNCATED,
                (Some(case), Some(c)) => {
                    let text = c.text.clone();
                    self.answers.push(RealAnswer { case, text });
                    continue;
                }
            };
            *self.skipped.entry(left_out).or_default() += 1;
        }
    }
}
