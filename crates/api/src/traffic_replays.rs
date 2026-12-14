//! Traffic replays (track residue, M32): `POST /v1/replays`, `GET /v1/replays[/{id}]`.
//!
//! A replay is recorded traffic re-answered by a candidate configuration and scored against what
//! production actually served. It is **stored as benchmark runs** — a served arm and a candidate
//! arm under one benchmark per `(project, name)` whose `target` carries the reserved
//! [`REPLAY_KEY`] — so this module adds no table and no `Store` method: the write registers the
//! benchmark, the reads project its runs.
//!
//! Named `traffic_replays` because `replay` already means something else in this crate (the
//! idempotent-write rule, `crate::replay`).
//!
//! The write door is [`crate::traffic_replays_start`]; this module is the reads. A replay's id is
//! its candidate-arm run id — `POST /v1/benchmark-runs` accepts a caller-chosen id, so the id can
//! be promised at registration, before a single request is replayed. A replay started in `queue`
//! mode therefore has an id before it has a run, and `GET /v1/replays/{id}` answers for it in the
//! meantime with the job's standing.

use axum::{
    extract::{Path, Query, State},
    http::HeaderMap,
    Json,
};
use serde::Deserialize;
use serde_json::{json, Value};

use lighttrack_core::{Benchmark, BenchmarkRun, Job, JobKind, REPLAY_KEY};

use crate::auth::Principal;
use crate::error::ApiError;
use crate::guards::{authenticate, resolve_read_project};
use crate::state::{spawn_db, AppState};

const DEFAULT_LIMIT: usize = 50;
const MAX_LIMIT: usize = 500;
/// Jobs read back when a replay id names no recorded run yet: is it one still in the queue?
const JOB_LOOKBACK: usize = 500;

pub(crate) fn replay_name(b: &Benchmark) -> Option<&str> {
    b.target.get(REPLAY_KEY)?.get("name")?.as_str()
}

/// The project's replay benchmarks — the ones this door registered.
pub(crate) async fn replay_benchmarks(
    st: &AppState,
    project: &str,
) -> Result<Vec<Benchmark>, ApiError> {
    let store = st.store.clone();
    let pid = project.to_string();
    let all = spawn_db(move || store.list_benchmarks(&pid)).await?;
    Ok(all
        .into_iter()
        .filter(|b| replay_name(b).is_some())
        .collect())
}

/// A candidate-arm run and the benchmark it sits under: one replay.
struct Stored {
    bench: Benchmark,
    run: BenchmarkRun,
}

fn block(run: &BenchmarkRun) -> Option<&Value> {
    run.report.get(REPLAY_KEY).filter(|b| b.is_object())
}

fn is_candidate_arm(run: &BenchmarkRun) -> bool {
    block(run)
        .and_then(|b| b.get("arm"))
        .and_then(Value::as_str)
        == Some("candidate")
}

/// Every run under the project's replay benchmarks, served arms included.
async fn replay_runs(
    st: &AppState,
    project: &str,
    name: Option<&str>,
) -> Result<Vec<Stored>, ApiError> {
    let mut out = Vec::new();
    for bench in replay_benchmarks(st, project).await? {
        if name.is_some_and(|n| replay_name(&bench) != Some(n)) {
            continue;
        }
        let (store, pid, bid) = (st.store.clone(), project.to_string(), bench.id.clone());
        let runs =
            spawn_db(move || store.list_benchmark_runs(Some(pid.as_str()).into(), &bid)).await?;
        out.extend(runs.into_iter().map(|run| Stored {
            bench: bench.clone(),
            run,
        }));
    }
    Ok(out)
}

fn read_project(p: &Principal, requested: Option<&str>) -> Result<String, ApiError> {
    resolve_read_project(p, requested)?.ok_or_else(|| {
        ApiError::bad_request("project is required: replays are listed per project (?project=)")
    })
}

#[derive(Debug, Deserialize)]
pub(crate) struct ListParams {
    #[serde(default)]
    project: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    limit: Option<usize>,
}

fn summary(s: &Stored) -> Value {
    let b = block(&s.run).cloned().unwrap_or(Value::Null);
    json!({
        "id": s.run.id,
        "served_run_id": b["pair_run"],
        "benchmark_id": s.bench.id,
        "name": replay_name(&s.bench),
        "started_at": s.run.started_at,
        "finished_at": s.run.finished_at,
        "status": s.run.status,
        "n_cases": s.run.n_cases,
        "candidate": b["candidate"]["target"],
        "served_targets": b["served"]["targets"],
        "scored_by": b["scored_by"],
        "delta": b["paired"]["delta"],
        "p": b["paired"]["p"],
        "transitions": b["transitions"],
        "manifest_sha256": b["manifest_sha256"],
        // Whether this replay is an A/A measurement, and the floor it carries: what a later
        // replay of the same traffic looks up.
        "aa": b["aa"].as_bool().unwrap_or(false),
        "aa_floor": b["aa_floor"],
    })
}

pub(crate) async fn list_replays(
    State(st): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<ListParams>,
) -> Result<Json<Value>, ApiError> {
    let p = authenticate(&st, &headers).await?;
    let project = read_project(&p, q.project.as_deref())?;
    let name = q.name.as_deref().map(str::trim).filter(|n| !n.is_empty());
    let mut rows: Vec<Stored> = replay_runs(&st, &project, name)
        .await?
        .into_iter()
        .filter(|s| is_candidate_arm(&s.run))
        .collect();
    rows.sort_by(|a, b| (b.run.started_at, &b.run.id).cmp(&(a.run.started_at, &a.run.id)));
    rows.truncate(q.limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT));
    Ok(Json(json!({
        "replays": rows.iter().map(summary).collect::<Vec<_>>(),
    })))
}

#[derive(Debug, Deserialize)]
pub(crate) struct GetParams {
    #[serde(default)]
    project: Option<String>,
}

fn arm(run: &BenchmarkRun) -> Value {
    json!({
        "run_id": run.id,
        "mean_score": run.mean_score,
        "pass_rate": run.pass_rate,
        "cost_usd": run.cost_usd,
    })
}

/// The `replay_run` job that will record (or failed to record) replay `id`.
async fn queued(st: &AppState, project: &str, id: &str) -> Result<Option<Job>, ApiError> {
    let (store, pid) = (st.store.clone(), project.to_string());
    let jobs =
        spawn_db(move || store.list_jobs(Some(pid.as_str()).into(), None, JOB_LOOKBACK)).await?;
    Ok(jobs.into_iter().find(|j| {
        j.kind() == Some(JobKind::ReplayRun) && j.payload["replay_id"].as_str() == Some(id)
    }))
}

/// A queued replay with no recorded run: the job's standing, and no block. `status` is the
/// **job's** (`queued` | `running` | `failed` | …), never a verdict — there is none yet.
fn pending(id: &str, project: &str, job: &Job) -> Value {
    json!({
        "id": id,
        "benchmark_id": job.payload["benchmark_id"],
        "project_id": project,
        "name": job.payload["name"].as_str().unwrap_or("all"),
        "status": job.status,
        "pending": true,
        "job": { "id": job.id, "status": job.status, "progress": job.progress,
                 "error": job.error, "created_at": job.created_at,
                 "updated_at": job.updated_at },
        REPLAY_KEY: Value::Null,
    })
}

pub(crate) async fn get_replay(
    State(st): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(q): Query<GetParams>,
) -> Result<Json<Value>, ApiError> {
    let p = authenticate(&st, &headers).await?;
    let project = read_project(&p, q.project.as_deref())?;
    let runs = replay_runs(&st, &project, None).await?;
    let Some(found) = runs
        .iter()
        .find(|s| s.run.id == id && is_candidate_arm(&s.run))
    else {
        // Not recorded yet. A replay started in queue mode exists as a job before it exists as a
        // run, and the key that started it cannot read the job queue — so it is answered here.
        return match queued(&st, &project, &id).await? {
            Some(job) => Ok(Json(pending(&id, &project, &job))),
            None => Err(ApiError::not_found(format!(
                "replay '{id}' not found (a replay's id is its candidate-arm run id)"
            ))),
        };
    };
    let b = block(&found.run).cloned().unwrap_or(Value::Null);
    // The served arm is the other run of the pair. Absent only if its record never arrived, and
    // then the block (which both arms carry whole) still says everything about it but its mean.
    let served = b["pair_run"]
        .as_str()
        .and_then(|sid| runs.iter().find(|s| s.run.id == sid))
        .map(|s| arm(&s.run))
        .unwrap_or(Value::Null);
    Ok(Json(json!({
        "id": found.run.id,
        "benchmark_id": found.bench.id,
        "project_id": found.bench.project_id,
        "name": replay_name(&found.bench),
        "started_at": found.run.started_at,
        "finished_at": found.run.finished_at,
        "status": found.run.status,
        "n_cases": found.run.n_cases,
        "served": served,
        "candidate": arm(&found.run),
        REPLAY_KEY: b,
    })))
}
