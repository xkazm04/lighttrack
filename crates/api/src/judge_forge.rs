//! `/v1/label-splits`: test a changed judge on labels the change never saw.
//!
//! - `POST /v1/label-splits` cuts the labelled pairs of a (rubric, judge) into a train half and a
//!   sealed half by a rule on the case, and reports the stock judge on the train half only.
//! - `POST /v1/judge-trials` tries candidates on the train half ([`crate::judge_forge_trials`]).
//! - `POST …/{id}/unseal` reads the sealed half once: the stock judge and one chosen candidate.
//! - `POST …/{id}/accept` mints the rubric version a `better` threshold earned
//!   ([`crate::judge_forge_accept`]).
//!
//! Nothing here writes a calibration. A rubric version made by `accept` starts `unknown` like any
//! other and earns trust the way every judge does: a run, then labels.

use axum::{
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use lighttrack_core::time::Timestamp;
use serde::Deserialize;
use serde_json::{json, Value};

use lighttrack_core::calibration_trust::{MIN_CLASS_N, MIN_TRUST_N};
use lighttrack_core::{
    canonical_judge_key, kappa_at, new_id, pairs_digest, JudgeForgeResult, JudgeTrial,
    JudgeTrialKind, LabelSplit, SplitHalf, SplitUnseal,
};

use crate::error::ApiError;
use crate::guards::{authenticate, resolve_read_project};
use crate::judge_forge_pairs::{counts, gather, Gathered, HalfCounts};
use crate::label_sessions::write_scope;
use crate::labels::write_project;
use crate::state::{spawn_db, AppState};

/// Earlier splits of a rubric read when counting how often its sealed cases were opened.
const PRIOR_SPLITS: usize = 200;

#[derive(Deserialize)]
pub(crate) struct CreateReq {
    #[serde(default)]
    project_id: Option<String>,
    rubric_id: String,
    /// `[provider/]model`; matched and stored under the canonical key.
    judge: String,
    /// Only this benchmark's labelled cells.
    #[serde(default)]
    benchmark_id: Option<String>,
}

fn enough(c: &HalfCounts) -> bool {
    c.n >= MIN_TRUST_N && c.human_pass >= MIN_CLASS_N && c.human_fail >= MIN_CLASS_N
}

pub(crate) async fn create_split(
    State(st): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<CreateReq>,
) -> Result<Json<Value>, ApiError> {
    let p = authenticate(&st, &headers).await?;
    let project = write_project(&p, req.project_id.as_deref())?;
    if req.judge.trim().is_empty() || req.rubric_id.trim().is_empty() {
        return Err(ApiError::bad_request("rubric_id and judge are required"));
    }
    let judge = canonical_judge_key(req.judge.trim());
    let benchmark = req.benchmark_id.filter(|b| !b.trim().is_empty());
    let g = gather(
        &st,
        &project,
        req.rubric_id.trim(),
        &judge,
        benchmark.as_deref(),
        None,
    )
    .await?;
    let line = g.rubric.threshold;
    let (train, sealed) = (g.half(SplitHalf::Train), g.half(SplitHalf::Sealed));
    let (tc, sc) = (counts(&train, line), counts(&sealed, line));
    if !enough(&tc) || !enough(&sc) {
        return Err(ApiError::conflict(format!(
            "insufficient_labels: each half needs at least {MIN_TRUST_N} labelled pairs and \
             {MIN_CLASS_N} of each human class. train: {} pairs ({} pass, {} fail) on {} cases; \
             sealed: {} pairs ({} pass, {} fail) on {} cases. Label more cells with `lt labels \
             sprint`; the cut is a rule on the case and cannot be redrawn",
            tc.n,
            tc.human_pass,
            tc.human_fail,
            tc.cases,
            sc.n,
            sc.human_pass,
            sc.human_fail,
            sc.cases
        )));
    }
    let split = LabelSplit {
        id: new_id(),
        project_id: project,
        rubric_id: g.rubric.id.clone(),
        judge,
        benchmark_id: benchmark,
        pairs_digest: pairs_digest(&g.pairs, line),
        train_n: tc.n,
        sealed_n: sc.n,
        train_cases: tc.cases,
        sealed_cases: sc.cases,
        train_stock: kappa_at(&train, line, line),
        unsealed_at: None,
        unsealed_trial_id: None,
        sealed_result: None,
        accepted_rubric_id: None,
        created_at: Timestamp::now(),
    };
    let (store, s2) = (st.store.clone(), split.clone());
    spawn_db(move || store.insert_label_split(&s2)).await?;
    Ok(Json(json!({ "split": split, "excluded": g.excluded })))
}

/// The split `id` in `project` (any project when `None`), or 404.
pub(crate) async fn load(
    st: &AppState,
    project: Option<String>,
    id: &str,
) -> Result<LabelSplit, ApiError> {
    let (store, id) = (st.store.clone(), id.to_string());
    spawn_db(move || store.get_label_split(project.as_deref().into(), &id))
        .await?
        .ok_or_else(|| ApiError::not_found("label split not found"))
}

pub(crate) async fn trials_of(st: &AppState, s: &LabelSplit) -> Result<Vec<JudgeTrial>, ApiError> {
    let (store, pid, sid) = (st.store.clone(), s.project_id.clone(), s.id.clone());
    spawn_db(move || store.list_judge_trials(Some(pid.as_str()).into(), &sid)).await
}

/// The pairs a stored split was made of, or a 409 when the project no longer yields them.
pub(crate) async fn pairs_of(st: &AppState, s: &LabelSplit) -> Result<Gathered, ApiError> {
    let g = gather(
        st,
        &s.project_id,
        &s.rubric_id,
        &s.judge,
        s.benchmark_id.as_deref(),
        Some(s.created_at),
    )
    .await?;
    if pairs_digest(&g.pairs, g.rubric.threshold) != s.pairs_digest {
        return Err(ApiError::conflict(
            "pairs_changed: the verdicts and labels this split was made of no longer read the \
             same (a verdict or label was removed, or the rubric's pass line moved). Make a new \
             split",
        ));
    }
    Ok(g)
}

#[derive(Deserialize)]
pub(crate) struct ReadQuery {
    pub(crate) project: Option<String>,
}

pub(crate) async fn get_split(
    State(st): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(q): Query<ReadQuery>,
) -> Result<Json<Value>, ApiError> {
    let p = authenticate(&st, &headers).await?;
    let s = load(&st, resolve_read_project(&p, q.project.as_deref())?, &id).await?;
    let trials = trials_of(&st, &s).await?;
    Ok(Json(json!({ "split": s, "trials": trials })))
}

#[derive(Deserialize)]
pub(crate) struct UnsealReq {
    #[serde(default)]
    project_id: Option<String>,
    trial_id: String,
}

/// The 409 a spent split answers with: the error envelope, plus the result that was stored.
fn already_unsealed(s: &LabelSplit) -> Response {
    let body = json!({
        "error": {
            "code": "conflict",
            "message": format!(
                "already_unsealed: this split's sealed half was read at {} for trial {}; it is \
                 read once. The stored result is in `result`",
                s.unsealed_at
                    .map(lighttrack_store::codec::fmt_ts)
                    .unwrap_or_default(),
                s.unsealed_trial_id.as_deref().unwrap_or("?"),
            ),
        },
        "result": s.sealed_result,
    });
    (StatusCode::CONFLICT, Json(body)).into_response()
}

pub(crate) async fn unseal_split(
    State(st): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(req): Json<UnsealReq>,
) -> Result<Response, ApiError> {
    let p = authenticate(&st, &headers).await?;
    let s = load(&st, write_scope(&p, req.project_id.as_deref())?, &id).await?;
    if s.unsealed_at.is_some() {
        return Ok(already_unsealed(&s));
    }
    let trial = trials_of(&st, &s)
        .await?
        .into_iter()
        .find(|t| t.id == req.trial_id && t.half == SplitHalf::Train)
        .ok_or_else(|| ApiError::not_found("no train-half trial with that id on this split"))?;
    let tuned_line = match trial.kind {
        JudgeTrialKind::Threshold => trial
            .candidate
            .get("threshold")
            .and_then(Value::as_f64)
            .ok_or_else(|| ApiError::internal("a threshold trial without a threshold"))?,
        JudgeTrialKind::JudgeModel => {
            return Err(ApiError::conflict(
                "a judge_model trial is a train-half reading only: the sealed half's answers are \
                 never handed to a judge, so there is nothing to read it against here. To earn \
                 trust for that judge, set it on the benchmark, rerun, and label the run",
            ))
        }
    };

    let g = pairs_of(&st, &s).await?;
    let (line, sealed) = (g.rubric.threshold, g.half(SplitHalf::Sealed));
    let (store, pid, rid) = (st.store.clone(), s.project_id.clone(), s.rubric_id.clone());
    let earlier =
        spawn_db(move || store.list_label_splits(Some(pid.as_str()).into(), &rid, PRIOR_SPLITS))
            .await?;
    let prior = earlier
        .iter()
        .filter(|x| x.id != s.id && x.judge == s.judge && x.unsealed_at.is_some())
        .count() as u32;
    let result = JudgeForgeResult::new(
        &trial,
        kappa_at(&sealed, line, line),
        kappa_at(&sealed, line, tuned_line),
        prior,
    );

    // The compare-and-set first: only the caller that opened the half may write its trial row.
    let unseal = SplitUnseal {
        trial_id: trial.id.clone(),
        result: result.clone(),
        at: Timestamp::now(),
    };
    let (store, pid, sid) = (st.store.clone(), s.project_id.clone(), s.id.clone());
    let won = spawn_db(move || store.unseal_label_split(Some(pid.as_str()).into(), &sid, &unseal))
        .await?;
    if !won {
        let now = load(&st, Some(s.project_id.clone()), &s.id).await?;
        return Ok(already_unsealed(&now));
    }
    if let Some(kappa) = result.tuned.kappa {
        let row = JudgeTrial {
            id: new_id(),
            half: SplitHalf::Sealed,
            kappa,
            kappa_lo: result.tuned.kappa_lo,
            kappa_hi: result.tuned.kappa_hi,
            n: result.tuned.n,
            evidence: Some(json!({ "table": result.tuned.table, "train_trial_id": trial.id })),
            created_at: Timestamp::now(),
            ..trial
        };
        let store = st.store.clone();
        spawn_db(move || store.insert_judge_trial(&row)).await?;
    }
    Ok(Json(json!({ "split_id": s.id, "result": result })).into_response())
}

#[cfg(test)]
#[path = "tests_judge_forge.rs"]
mod tests;
