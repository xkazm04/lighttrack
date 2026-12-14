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
//! **The door.** `POST /v1/replays` is the only writer of `target.replay`
//! (`POST /v1/projects/{id}/benchmarks` refuses the key by name), and it is `Key(Operate)`: it
//! starts a measurement and edits nothing the measurement is read against. In `caller` mode it
//! mints the two run ids and hands them back; whoever runs the arms records them through
//! `POST /v1/benchmark-runs`, which keeps its own `Key(Manage)` bar. The replay's id is its
//! candidate-arm run id — that route accepts a caller-chosen id, so the id can be promised here,
//! before a single request is replayed.

use axum::{
    extract::{Path, Query, State},
    http::HeaderMap,
    Json,
};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use lighttrack_core::{new_id, Benchmark, BenchmarkRun, Scope, REPLAY_KEY};

use crate::auth::Principal;
use crate::auth_scopes::ensure_scope;
use crate::error::ApiError;
use crate::guards::{authenticate, resolve_read_project};
use crate::state::{spawn_db, AppState};

const MODE_CALLER: &str = "caller";
const MAX_NAME_CHARS: usize = 200;
const DEFAULT_LIMIT: usize = 50;
const MAX_LIMIT: usize = 500;

#[derive(Debug, Deserialize)]
pub(crate) struct StartReplayReq {
    #[serde(default)]
    project_id: Option<String>,
    name: String,
    candidate: String,
    #[serde(default)]
    rubric_id: Option<String>,
    #[serde(default)]
    judge_model: Option<String>,
    #[serde(default)]
    mode: Option<String>,
}

#[derive(Debug, Serialize)]
pub(crate) struct StartedReplay {
    /// The id the candidate-arm run is recorded under, and the replay's id from then on.
    replay_id: String,
    served_run_id: String,
    benchmark_id: String,
    project_id: String,
    name: String,
    mode: &'static str,
}

/// Which project a replay is registered in. A project key replays its own traffic and nobody
/// else's; an operator names the project.
fn write_project(p: &Principal, requested: Option<&str>) -> Result<String, ApiError> {
    let requested = requested.map(str::trim).filter(|s| !s.is_empty());
    match p {
        Principal::Project { project_id, .. } => match requested {
            Some(r) if r != project_id => {
                Err(ApiError::forbidden("key not authorized for that project"))
            }
            _ => Ok(project_id.clone()),
        },
        Principal::Admin | Principal::Dev => requested.map(str::to_string).ok_or_else(|| {
            ApiError::bad_request(
                "project_id is required: name the project whose traffic to replay",
            )
        }),
    }
}

fn replay_name(b: &Benchmark) -> Option<&str> {
    b.target.get(REPLAY_KEY)?.get("name")?.as_str()
}

/// The project's replay benchmarks — the ones this door registered.
async fn replay_benchmarks(st: &AppState, project: &str) -> Result<Vec<Benchmark>, ApiError> {
    let store = st.store.clone();
    let pid = project.to_string();
    let all = spawn_db(move || store.list_benchmarks(&pid)).await?;
    Ok(all
        .into_iter()
        .filter(|b| replay_name(b).is_some())
        .collect())
}

pub(crate) async fn start_replay(
    State(st): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<StartReplayReq>,
) -> Result<Json<StartedReplay>, ApiError> {
    let p = authenticate(&st, &headers).await?;
    ensure_scope(&p, Scope::Operate)?;
    let project = write_project(&p, req.project_id.as_deref())?;
    let name = req.name.trim().to_string();
    if name.is_empty() || name.chars().count() > MAX_NAME_CHARS {
        return Err(ApiError::bad_request(format!(
            "name must be 1..={MAX_NAME_CHARS} characters: the use case or route the replay draws \
             from, or 'all'"
        )));
    }
    if req.candidate.trim().is_empty() {
        return Err(ApiError::bad_request(
            "candidate is required: 'provider/model[@effort]' or an http(s) target URL",
        ));
    }
    match req.mode.as_deref().unwrap_or(MODE_CALLER) {
        MODE_CALLER => {}
        other => {
            return Err(ApiError::bad_request(format!(
                "mode '{other}' is not available: this server registers replays in 'caller' mode \
                 only (the caller runs both arms and records the runs)"
            )))
        }
    }
    let rubric_id = req
        .rubric_id
        .map(|r| r.trim().to_string())
        .filter(|r| !r.is_empty());
    if let Some(rid) = &rubric_id {
        let (store, rid2, pid) = (st.store.clone(), rid.clone(), project.clone());
        let found = spawn_db(move || store.get_rubric(Some(pid.as_str()).into(), &rid2)).await?;
        if found.is_none() {
            return Err(ApiError::bad_request(format!(
                "rubric_id '{rid}' is not a rubric of project '{project}'"
            )));
        }
    }

    let existing = replay_benchmarks(&st, &project)
        .await?
        .into_iter()
        .find(|b| replay_name(b) == Some(name.as_str()));
    let benchmark_id = match existing {
        Some(b) => b.id,
        None => {
            let b = Benchmark {
                id: new_id(),
                project_id: project.clone(),
                name: format!("replay: {name}"),
                rubric: String::new(),
                judge_model: req
                    .judge_model
                    .filter(|j| !j.trim().is_empty())
                    .unwrap_or_else(|| "opus@xhigh".to_string()),
                target: json!({ REPLAY_KEY: { "name": name } }),
                dataset_ref: None,
                dataset: Vec::new(),
                rubric_id,
                baseline_score: None,
                use_case: None,
                created_at: Utc::now(),
            };
            let (store, b2) = (st.store.clone(), b.clone());
            spawn_db(move || store.create_benchmark(&b2)).await?;
            b.id
        }
    };
    Ok(Json(StartedReplay {
        replay_id: new_id(),
        served_run_id: new_id(),
        benchmark_id,
        project_id: project,
        name,
        mode: MODE_CALLER,
    }))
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

pub(crate) async fn get_replay(
    State(st): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(q): Query<GetParams>,
) -> Result<Json<Value>, ApiError> {
    let p = authenticate(&st, &headers).await?;
    let project = read_project(&p, q.project.as_deref())?;
    let runs = replay_runs(&st, &project, None).await?;
    let found = runs
        .iter()
        .find(|s| s.run.id == id && is_candidate_arm(&s.run))
        .ok_or_else(|| {
            ApiError::not_found(format!(
                "replay '{id}' not found (a replay's id is its candidate-arm run id)"
            ))
        })?;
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
