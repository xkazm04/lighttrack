//! Seeding a LightTrack from the recorded run. Every write is idempotent: the project and rubric by
//! their keys, the benchmark by name, events/scores/labels by derived ids the API replays, and runs
//! by id against the benchmark's stored runs.

use anyhow::{bail, Result};
use reqwest::Method;
use serde_json::{json, Value};

use super::aggregate::{TargetAgg, TRIAGE_DIM};
use super::api::{reason, Api};
use super::bodies::{self, BENCHMARK_NAME};
use super::bodies_judge;
use super::derive::Cell;
use super::pack::Pack;
use super::pack_judges::Judge;
use crate::query::Query;

/// Both sides of the calibration are 0/1 (a label is 0 or 1, the recorded dimension a judge score),
/// so the midpoint binarizes them without favouring either class.
const CALIBRATION_THRESHOLD: f64 = 0.5;

#[derive(Default)]
pub(crate) struct Counts {
    pub(crate) events_new: usize,
    pub(crate) events_replayed: usize,
    pub(crate) scores: usize,
    pub(crate) labels: usize,
    pub(crate) runs_new: usize,
    pub(crate) runs_kept: usize,
    /// Verdicts by the recording's non-primary judges.
    pub(crate) judge_scores: usize,
}

/// Create the project, or reuse it on 409. Returns whether it was created.
pub(crate) fn ensure_project(api: &Api, id: &str) -> Result<bool> {
    let body = json!({ "id": id, "name": format!("lt demo: issue triage ({id})") });
    match api.send(Method::POST, "/v1/projects", Some(&body))? {
        (s, _) if (200..300).contains(&s) => Ok(true),
        (409, _) => Ok(false),
        (s, v) => bail!("creating project '{id}' answered HTTP {s}: {}", reason(&v)),
    }
}

/// The rubric, keyed by name: an identical re-post answers the stored one.
pub(crate) fn ensure_rubric(api: &Api, project: &str, rubric: &Value) -> Result<String> {
    let path = format!("/v1/projects/{project}/rubrics");
    match api.send(Method::POST, &path, Some(rubric))? {
        (s, v) if (200..300).contains(&s) => id_of(&v, "rubric"),
        // The rubric changed between releases: this project holds an earlier version's replay.
        (409, _) => bail!(
            "project '{project}' already holds a replay from another lt version, whose rubric of the \
             same name differs. Run `lt demo --reset` to replay into a fresh project."
        ),
        (s, v) => bail!("creating the rubric answered HTTP {s}: {}", reason(&v)),
    }
}

/// The benchmark the recorded runs belong to, found by name or created with the fetched cases.
pub(crate) fn ensure_benchmark(
    api: &Api,
    project: &str,
    pack: &Pack,
    rubric_id: &str,
    cells: &[Cell],
) -> Result<(String, bool)> {
    let path = format!("/v1/projects/{project}/benchmarks");
    let existing = api.get(&path)?;
    if let Some(b) = existing.as_array().into_iter().flatten().find(|b| {
        b.get("name").and_then(Value::as_str) == Some(BENCHMARK_NAME)
            && b.get("rubric_id").and_then(Value::as_str) == Some(rubric_id)
    }) {
        return Ok((id_of(b, "benchmark")?, false));
    }
    // One case per fetched item, in case order: what `lt-runner bench` re-judges live.
    let mut dataset: Vec<Value> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for c in cells {
        if seen.insert(c.item.id.as_str()) {
            dataset.push(json!({ "input": c.input, "expected": c.item.kind }));
        }
    }
    let v = api.post(&path, &bodies::benchmark(pack, rubric_id, dataset))?;
    Ok((id_of(&v, "benchmark")?, true))
}

/// One event and its recorded verdict per cell, then the maintainers' label on it.
pub(crate) fn seed_cells(
    api: &Api,
    project: &str,
    pack: &Pack,
    rubric_id: &str,
    cells: &[Cell],
    counts: &mut Counts,
) -> Result<()> {
    for c in cells {
        let ev = api.post("/v1/events", &bodies::event(project, pack, c))?;
        if ev.get("duplicate").and_then(Value::as_bool) == Some(true) {
            counts.events_replayed += 1;
        } else {
            counts.events_new += 1;
        }
        api.post("/v1/scores", &bodies::score(project, pack, c, rubric_id))?;
        counts.scores += 1;
        api.post("/v1/labels", &bodies::label(project, pack, c, rubric_id))?;
        counts.labels += 1;
    }
    Ok(())
}

/// A non-primary judge: its rubric (context inlined; keyed by name, so a re-run reuses it) and its
/// recorded verdict on every cell it has one for. Returns the rubric id its calibration is keyed by.
pub(crate) fn seed_judge(
    api: &Api,
    project: &str,
    pack: &Pack,
    judge: &Judge,
    cells: &[Cell],
    counts: &mut Counts,
) -> Result<String> {
    let rubric_id = ensure_rubric(api, project, &judge.rubric)?;
    for c in cells {
        if let Some(body) = bodies_judge::score(project, pack, judge, c, &rubric_id) {
            api.post("/v1/scores", &body)?;
            counts.judge_scores += 1;
        }
    }
    Ok(rubric_id)
}

/// The server pairs the stored verdicts with the stored labels and measures κ itself, so the record
/// is `server_computed` rather than a number this client claims. Calibrations are append-only (the
/// history is what a drift check reads), so a re-run first measures without recording and records
/// only when the answer differs from the stored measurement — replaying the same pairs is not a
/// second observation.
pub(crate) fn calibrate(api: &Api, project: &str, judge: &str, rubric_id: &str) -> Result<Value> {
    let body = |dry_run: bool| {
        json!({
            "project_id": project, "judge": judge, "rubric_id": rubric_id,
            "dimension": TRIAGE_DIM, "threshold": CALIBRATION_THRESHOLD, "dry_run": dry_run,
        })
    };
    let dry = api.post("/v1/calibrations/compute", &body(true))?;
    let stored = trust(api, project, judge, rubric_id)?;
    if same_measurement(&dry, stored.get("calibration")) {
        return Ok(dry);
    }
    api.post("/v1/calibrations/compute", &body(false))
}

/// The stored record is a server-computed measurement of the same pairs with the same outcome.
pub(crate) fn same_measurement(dry: &Value, stored: Option<&Value>) -> bool {
    let Some(rec) = stored else {
        return false;
    };
    let m = &dry["metrics"];
    let close = |a: Option<f64>, b: Option<f64>| match (a, b) {
        (Some(a), Some(b)) => (a - b).abs() < 1e-9,
        _ => false,
    };
    rec.get("provenance").and_then(Value::as_str) == Some("server_computed")
        && rec.get("n").and_then(Value::as_u64) == m.get("n").and_then(Value::as_u64)
        && close(
            rec.get("kappa").and_then(Value::as_f64),
            m.get("kappa").and_then(Value::as_f64),
        )
        && ["human_pass", "judge_pass"].iter().all(|k| {
            rec.pointer(&format!("/evidence/{k}"))
                .and_then(Value::as_u64)
                == m.get(*k).and_then(Value::as_u64)
        })
}

pub(crate) fn trust(api: &Api, project: &str, judge: &str, rubric_id: &str) -> Result<Value> {
    let mut q = Query::new("/v1/judges/trust");
    q.push("project", Some(project));
    q.push("rubric_id", Some(rubric_id));
    q.push("judge", Some(judge));
    q.push("dimension", Some(TRIAGE_DIM));
    api.get(&q.finish())
}

/// One run per target, skipping the ids the benchmark already has.
pub(crate) fn record_runs(
    api: &Api,
    project: &str,
    bench_id: &str,
    pack: &Pack,
    rubric_id: &str,
    aggs: &[TargetAgg],
    counts: &mut Counts,
) -> Result<()> {
    let stored = api.get(&format!("/v1/benchmarks/{bench_id}/runs"))?;
    let have: Vec<&str> = stored
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|r| r.get("id").and_then(Value::as_str))
        .collect();
    for a in aggs {
        let run = bodies::run(project, bench_id, pack, rubric_id, a);
        if run["id"].as_str().is_some_and(|id| have.contains(&id)) {
            counts.runs_kept += 1;
            continue;
        }
        api.post("/v1/benchmark-runs", &run)?;
        counts.runs_new += 1;
    }
    Ok(())
}

fn id_of(v: &Value, what: &str) -> Result<String> {
    match v.get("id").and_then(Value::as_str) {
        Some(id) => Ok(id.to_string()),
        None => bail!("the API's {what} answer carried no id: {v}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_replayed_measurement_is_not_recorded_twice() {
        let dry = json!({"metrics": {"n": 6, "kappa": 0.5714, "human_pass": 4, "judge_pass": 5}});
        let rec = json!({"provenance": "server_computed", "n": 6, "kappa": 0.5714,
                         "evidence": {"human_pass": 4, "judge_pass": 5}});
        assert!(same_measurement(&dry, Some(&rec)));
        assert!(!same_measurement(&dry, None), "never measured: record it");
        let claimed = json!({"provenance": "client_claimed", "n": 6, "kappa": 0.5714,
                             "evidence": {"human_pass": 4, "judge_pass": 5}});
        assert!(
            !same_measurement(&dry, Some(&claimed)),
            "a client claim is replaced by a measurement"
        );
        let moved = json!({"provenance": "server_computed", "n": 6, "kappa": 0.4,
                           "evidence": {"human_pass": 4, "judge_pass": 5}});
        assert!(!same_measurement(&dry, Some(&moved)));
    }
}
