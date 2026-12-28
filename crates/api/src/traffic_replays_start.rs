//! `POST /v1/replays` (track residue, M32): the one door a traffic replay starts at.
//!
//! It is the only writer of the reserved `target.replay` key (`POST /v1/projects/{id}/benchmarks`
//! refuses it by name), and it is `Key(Operate)`: it starts a measurement and edits nothing the
//! measurement is read against. Two modes:
//!
//! * **`caller`** (the default, and what `lt-runner replay` sends): mint the two run ids and hand
//!   them back. Whoever runs the arms records them through `POST /v1/benchmark-runs`, which keeps
//!   its own `Key(Manage)` bar.
//! * **`queue`**: the same registration, plus a `replay_run` job carrying it — `lt-runner serve`
//!   runs both arms and records them under the ids promised here. This is the mode an agent uses:
//!   it holds an operate key and no key that could record a verdict.
//!
//! What bounds a queued replay started with a project key (decision D57): `n` is capped at
//! [`MAX_REPLAY_N`] requests, `max_cost_usd` is required and is the ceiling on what the candidate
//! arm may spend generating, and the candidate must be a model spec — never a URL, because the
//! worker would send recorded requests to it.

use axum::{extract::State, http::HeaderMap, Json};
use lighttrack_core::time::Timestamp;
use serde::Deserialize;
use serde_json::{json, Value};

use lighttrack_core::{
    new_id, Benchmark, JobKind, ReplayRegistration, ReplayRunPayload, Scope, MAX_REPLAY_N,
    REPLAY_KEY,
};

use crate::auth::Principal;
use crate::auth_scopes::ensure_scope;
use crate::error::ApiError;
use crate::guards::authenticate;
use crate::jobs_enqueue::{checked_ceiling, enqueue};
use crate::state::{spawn_db, AppState};
use crate::traffic_replays::{replay_benchmarks, replay_name};

const MODE_CALLER: &str = "caller";
const MODE_QUEUE: &str = "queue";
const MAX_NAME_CHARS: usize = 200;
/// The name a replay over all of a project's traffic is filed under.
const ALL_TRAFFIC: &str = "all";

#[derive(Debug, Deserialize)]
pub(crate) struct StartReplayReq {
    #[serde(default)]
    project_id: Option<String>,
    name: String,
    #[serde(default)]
    candidate: Option<String>,
    #[serde(default)]
    rubric_id: Option<String>,
    #[serde(default)]
    judge_model: Option<String>,
    #[serde(default)]
    mode: Option<String>,
    // What a queued replay additionally states: `lt-runner replay`'s flags, as data.
    #[serde(default)]
    since: Option<String>,
    #[serde(default)]
    until: Option<String>,
    #[serde(default)]
    served: Option<String>,
    #[serde(default)]
    system_prompt: Option<String>,
    #[serde(default)]
    n: Option<u32>,
    #[serde(default)]
    strategy: Option<String>,
    #[serde(default)]
    score_by: Option<String>,
    #[serde(default)]
    policy: Option<String>,
    #[serde(default)]
    aa: bool,
    #[serde(default)]
    store_answers: Option<bool>,
    #[serde(default)]
    max_cost_usd: Option<f64>,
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

fn trimmed(s: Option<String>) -> Option<String> {
    s.map(|x| x.trim().to_string()).filter(|x| !x.is_empty())
}

fn is_url(candidate: &str) -> bool {
    let c = candidate.to_ascii_lowercase();
    c.starts_with("http://") || c.starts_with("https://")
}

/// The job payload of a queued replay. Everything a worker would otherwise discover is refused
/// here, by name, before a job exists.
fn queued_payload(
    p: &Principal,
    project: &str,
    name: &str,
    req: &mut StartReplayReq,
    candidate: Option<String>,
    rubric_id: Option<String>,
    registration: ReplayRegistration,
) -> Result<Value, ApiError> {
    let since = trimmed(req.since.take()).ok_or_else(|| {
        ApiError::bad_request(
            "since is required in queue mode: the start of the window (`7d`, `36h`, or RFC3339)",
        )
    })?;
    let max_cost_usd = checked_ceiling(p, req.max_cost_usd)?;
    if matches!(p, Principal::Project { .. }) && candidate.as_deref().is_some_and(is_url) {
        return Err(ApiError::bad_request(
            "an http(s) candidate can be queued only with the admin key: the worker would send \
             this project's recorded requests to that URL. Name a 'provider/model[@effort]', or \
             run `lt-runner replay --candidate <url>` yourself",
        ));
    }
    let payload = ReplayRunPayload {
        project: project.to_string(),
        since,
        until: trimmed(req.until.take()),
        // `all` is the name of the unfiltered window, not a use case called "all".
        name: Some(name.to_string()).filter(|n| n != ALL_TRAFFIC),
        served: trimmed(req.served.take()),
        candidate,
        system_prompt: req.system_prompt.take().filter(|s| !s.is_empty()),
        n: req.n.unwrap_or(100),
        strategy: trimmed(req.strategy.take()).unwrap_or_else(|| "recent".to_string()),
        score_by: trimmed(req.score_by.take()).unwrap_or_else(|| "auto".to_string()),
        policy: trimmed(req.policy.take()),
        rubric_id,
        aa: req.aa,
        store_answers: req.store_answers.unwrap_or(true),
        max_cost_usd,
        registration: Some(registration),
    };
    payload.validate().map_err(ApiError::bad_request)?;
    serde_json::to_value(&payload).map_err(|e| ApiError::internal(e.to_string()))
}

pub(crate) async fn start_replay(
    State(st): State<AppState>,
    headers: HeaderMap,
    Json(mut req): Json<StartReplayReq>,
) -> Result<Json<Value>, ApiError> {
    let p = authenticate(&st, &headers).await?;
    ensure_scope(&p, Scope::Operate)?;
    let project = write_project(&p, req.project_id.as_deref())?;
    let name = req.name.trim().to_string();
    if name.is_empty() || name.chars().count() > MAX_NAME_CHARS {
        return Err(ApiError::bad_request(format!(
            "name must be 1..={MAX_NAME_CHARS} characters: the use case or route the replay draws \
             from, or '{ALL_TRAFFIC}'"
        )));
    }
    let mode = match req.mode.as_deref().unwrap_or(MODE_CALLER) {
        MODE_CALLER => MODE_CALLER,
        MODE_QUEUE => MODE_QUEUE,
        other => {
            return Err(ApiError::bad_request(format!(
                "mode '{other}' is not one of '{MODE_CALLER}' (the caller runs both arms and \
                 records the runs) | '{MODE_QUEUE}' (a `replay_run` job is enqueued for \
                 `lt-runner serve`)"
            )))
        }
    };
    let candidate = trimmed(req.candidate.take());
    // An A/A replay in queue mode names no candidate: the worker takes the configuration that
    // served the window. A caller-mode registration always names what it is about to run.
    if candidate.is_none() && !(req.aa && mode == MODE_QUEUE) {
        return Err(ApiError::bad_request(
            "candidate is required: 'provider/model[@effort]' or an http(s) target URL",
        ));
    }
    let rubric_id = trimmed(req.rubric_id.take());
    if let Some(rid) = &rubric_id {
        let (store, rid2, pid) = (st.store.clone(), rid.clone(), project.clone());
        let found = spawn_db(move || store.get_rubric(Some(pid.as_str()).into(), &rid2)).await?;
        if found.is_none() {
            return Err(ApiError::bad_request(format!(
                "rubric_id '{rid}' is not a rubric of project '{project}'"
            )));
        }
    }
    let registration = |benchmark_id: String| ReplayRegistration {
        replay_id: new_id(),
        served_run_id: new_id(),
        benchmark_id,
    };
    // A queued replay is validated whole before anything is written: a refused request must not
    // leave a replay benchmark behind.
    let payload = match mode {
        MODE_QUEUE => Some(queued_payload(
            &p,
            &project,
            &name,
            &mut req,
            candidate,
            rubric_id.clone(),
            registration(String::new()),
        )?),
        _ => None,
    };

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
                judge_model: trimmed(req.judge_model.take())
                    .unwrap_or_else(|| "opus@xhigh".to_string()),
                target: json!({ REPLAY_KEY: { "name": name } }),
                dataset_ref: None,
                dataset: Vec::new(),
                rubric_id,
                baseline_score: None,
                use_case: None,
                created_at: Timestamp::now(),
            };
            let (store, b2) = (st.store.clone(), b.clone());
            spawn_db(move || store.create_benchmark(&b2)).await?;
            b.id
        }
    };
    let reg = registration(benchmark_id);
    let mut out = json!({
        "replay_id": reg.replay_id, "served_run_id": reg.served_run_id,
        "benchmark_id": reg.benchmark_id, "project_id": project, "name": name, "mode": mode,
    });
    if let Some(mut payload) = payload {
        for (k, v) in [
            ("replay_id", &reg.replay_id),
            ("served_run_id", &reg.served_run_id),
            ("benchmark_id", &reg.benchmark_id),
        ] {
            payload[k] = json!(v);
        }
        let job = enqueue(&st, Some(&project), JobKind::ReplayRun, payload).await?;
        out["job"] = serde_json::to_value(&job).map_err(|e| ApiError::internal(e.to_string()))?;
        out["max_n"] = json!(MAX_REPLAY_N);
    }
    Ok(Json(out))
}
