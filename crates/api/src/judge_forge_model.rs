//! Judge model candidates: the train half as a judge may see it, and the trial its verdicts earn.
//!
//! The API calls no judge. `lt-runner judge-forge` reads the train half's items here, re-judges
//! each stored answer with the candidate judge and posts one verdict per item; the labels never
//! leave the server, and κ is computed here. An item carries the case and the answer and nothing
//! else: no label, no stock verdict. No sealed-half item is ever served, which is why a
//! `judge_model` trial is a train-half reading and cannot be unsealed.

use std::collections::HashMap;

use axum::{
    extract::{Path, Query, State},
    http::HeaderMap,
    Json,
};
use lighttrack_core::time::Timestamp;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use lighttrack_core::{
    canonical_judge_key, kappa_at, new_id, Benchmark, ForgePair, JudgeTrial, JudgeTrialKind,
    LabelSplit, SplitHalf,
};

use crate::error::ApiError;
use crate::guards::{authenticate, resolve_read_project};
use crate::judge_forge::{load, pairs_of, ReadQuery};
use crate::judge_forge_pairs::{Gathered, Source};
use crate::state::{spawn_db, AppState};

/// One train-half pair a judge can be asked about again: its case and the answer it judged.
pub(crate) struct TrainItem {
    pair: ForgePair,
    score_id: String,
    input: String,
    expected: Option<String>,
    candidate: String,
}

/// Train-half pairs that cannot be re-judged, and why. They are left out of the items and of the
/// trial alike, and the stock judge is re-read on the same remainder so the two stay comparable.
#[derive(Debug, Default, Clone, Copy, Serialize)]
pub(crate) struct Unservable {
    /// No stored answer, or one that was clipped: the judge would not see what was judged.
    no_candidate: u32,
    /// The case's input is not in the benchmark's inline dataset any more.
    no_case: u32,
}

/// The train half's re-judgeable items.
pub(crate) async fn train_items(
    st: &AppState,
    s: &LabelSplit,
    g: &Gathered,
) -> Result<(Vec<TrainItem>, Unservable), ApiError> {
    let wanted: Vec<(ForgePair, Source)> = g
        .half_sources(SplitHalf::Train)
        .into_iter()
        .map(|(p, src)| (p.clone(), src.clone()))
        .collect();
    let (store, pid) = (st.store.clone(), s.project_id.clone());
    spawn_db(move || {
        let scope = || Some(pid.as_str()).into();
        let mut benches: HashMap<String, Option<Benchmark>> = HashMap::new();
        let (mut items, mut left) = (Vec::new(), Unservable::default());
        for (pair, src) in wanted {
            let candidate = store
                .get_score(scope(), &src.score_id)?
                .and_then(|score| score.detail)
                .and_then(|d| d.candidate)
                .filter(|c| !c.truncated)
                .map(|c| c.text);
            let Some(candidate) = candidate else {
                left.no_candidate += 1;
                continue;
            };
            if !benches.contains_key(&src.benchmark_id) {
                let b = store.get_benchmark(scope(), &src.benchmark_id)?;
                benches.insert(src.benchmark_id.clone(), b);
            }
            let index = usize::try_from(src.case_index)
                .ok()
                .and_then(|i| i.checked_sub(1));
            let case = benches
                .get(&src.benchmark_id)
                .and_then(Option::as_ref)
                .zip(index)
                .and_then(|(b, i)| b.dataset.get(i));
            let Some(case) = case else {
                left.no_case += 1;
                continue;
            };
            items.push(TrainItem {
                pair,
                score_id: src.score_id,
                input: case.input.clone(),
                expected: case.expected.clone(),
                candidate,
            });
        }
        Ok((items, left))
    })
    .await
}

/// `GET /v1/label-splits/{id}/items`: the train half, blind.
pub(crate) async fn list_items(
    State(st): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(q): Query<ReadQuery>,
) -> Result<Json<Value>, ApiError> {
    let p = authenticate(&st, &headers).await?;
    let s = load(&st, resolve_read_project(&p, q.project.as_deref())?, &id).await?;
    let g = pairs_of(&st, &s).await?;
    let (items, unservable) = train_items(&st, &s, &g).await?;
    let items: Vec<Value> = items
        .iter()
        .map(|i| {
            json!({
                "score_id": i.score_id, "case_key": i.pair.case_key, "input": i.input,
                "expected": i.expected, "candidate": i.candidate,
            })
        })
        .collect();
    Ok(Json(json!({
        "split_id": s.id, "half": SplitHalf::Train, "rubric_id": s.rubric_id,
        "items": items, "unservable": unservable,
    })))
}

/// A candidate judge's verdict on one train-half item: its overall value in 0..1.
#[derive(Deserialize)]
pub(crate) struct VerdictIn {
    score_id: String,
    value: f64,
}

/// Score a candidate judge on the train half from the verdicts a runner posted, and store the
/// trial. The stock judge is re-read on exactly the items the candidate judged.
pub(crate) async fn create_model_trial(
    st: &AppState,
    s: &LabelSplit,
    judge: &str,
    verdicts: Vec<VerdictIn>,
    cost_usd: Option<f64>,
) -> Result<Json<Value>, ApiError> {
    if judge.trim().is_empty() {
        return Err(ApiError::bad_request("judge must name a model"));
    }
    if verdicts
        .iter()
        .any(|v| !(v.value.is_finite() && (0.0..=1.0).contains(&v.value)))
    {
        return Err(ApiError::bad_request(
            "every verdict value must be within [0, 1]",
        ));
    }
    let g = pairs_of(st, s).await?;
    let (items, unservable) = train_items(st, s, &g).await?;
    if items.is_empty() {
        return Err(ApiError::conflict(
            "no_items: no train-half verdict of this split kept a complete answer and its case, \
             so there is nothing a judge can be asked about again",
        ));
    }
    let mut given: HashMap<&str, f64> = HashMap::new();
    for v in &verdicts {
        if given.insert(v.score_id.as_str(), v.value).is_some() {
            return Err(ApiError::bad_request(format!(
                "two verdicts for item '{}'",
                v.score_id
            )));
        }
    }
    let missing = items
        .iter()
        .filter(|i| !given.contains_key(i.score_id.as_str()))
        .count();
    if missing > 0 || given.len() != items.len() {
        return Err(ApiError::bad_request(format!(
            "a trial needs one verdict per train-half item: {} item(s), {} verdict(s), {missing} \
             item(s) without one. Read the items from GET /v1/label-splits/{}/items",
            items.len(),
            given.len(),
            s.id
        )));
    }
    let line = g.rubric.threshold;
    let stock: Vec<ForgePair> = items.iter().map(|i| i.pair.clone()).collect();
    let tried: Vec<ForgePair> = items
        .iter()
        .map(|i| ForgePair {
            judge: given[i.score_id.as_str()],
            ..i.pair.clone()
        })
        .collect();
    let (stock_on_same, k) = (kappa_at(&stock, line, line), kappa_at(&tried, line, line));
    let key = canonical_judge_key(judge);
    let mut out = json!({
        "split_id": s.id, "half": SplitHalf::Train, "rubric_threshold": line,
        "stock": s.train_stock, "stock_on_same": stock_on_same, "trials": [],
        "skipped": [], "unsealed": s.unsealed_at.is_some(), "unservable": unservable,
    });
    // One class on a side: there is no agreement to report, and a 0 would read as one.
    let Some(kappa) = k.kappa else {
        out["skipped"] = json!([{ "judge": key, "reason": "kappa_undefined" }]);
        return Ok(Json(out));
    };
    let trial = JudgeTrial {
        id: new_id(),
        project_id: s.project_id.clone(),
        split_id: s.id.clone(),
        kind: JudgeTrialKind::JudgeModel,
        candidate: json!({ "judge": key, "spec": judge }),
        half: SplitHalf::Train,
        kappa,
        kappa_lo: k.kappa_lo,
        kappa_hi: k.kappa_hi,
        n: k.n,
        evidence: Some(json!({
            "table": k.table, "stock_on_same": stock_on_same, "unservable": unservable,
        })),
        cost_usd: cost_usd.filter(|c| c.is_finite() && *c >= 0.0),
        created_at: Timestamp::now(),
    };
    let (store, row) = (st.store.clone(), trial.clone());
    spawn_db(move || store.insert_judge_trial(&row)).await?;
    out["trials"] = json!([trial]);
    Ok(Json(out))
}

#[cfg(test)]
#[path = "tests_judge_forge_model.rs"]
mod tests;
