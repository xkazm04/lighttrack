//! `/v1/judge-trials`: candidates tried on a split's train half.
//!
//! A threshold candidate reads the judge's stored scores at another pass line. No judge is
//! called, so a trial costs nothing and any number may be tried: that is what the train half is
//! for. Every trial is a stored row, so "we tried ten and kept the best" stays on the record.
//!
//! A judge model candidate arrives as verdicts a runner already made
//! ([`crate::judge_forge_model`]); the same route stores it, and this API still calls no judge.

use axum::{
    extract::{Query, State},
    http::HeaderMap,
    Json,
};
use lighttrack_core::time::Timestamp;
use serde::Deserialize;
use serde_json::{json, Value};

use lighttrack_core::judge_trial::{default_thresholds, MAX_TRIAL_CANDIDATES};
use lighttrack_core::{kappa_at, new_id, JudgeTrial, JudgeTrialKind, SplitHalf};

use crate::error::ApiError;
use crate::guards::{authenticate, resolve_read_project};
use crate::judge_forge::{load, pairs_of, trials_of};
use crate::judge_forge_model::{create_model_trial, VerdictIn};
use crate::label_sessions::write_scope;
use crate::state::{spawn_db, AppState};

#[derive(Deserialize)]
pub(crate) struct CreateReq {
    #[serde(default)]
    project_id: Option<String>,
    split_id: String,
    /// Pass lines to try, each within (0, 1]. Omitted = 0.50 to 0.95 in steps of 0.05.
    #[serde(default)]
    thresholds: Option<Vec<f64>>,
    /// A candidate judge (`[provider/]model[@effort]`). Its presence makes this a `judge_model`
    /// trial, scored from `verdicts`.
    #[serde(default)]
    judge: Option<String>,
    /// The candidate judge's verdict on each train-half item.
    #[serde(default)]
    verdicts: Option<Vec<VerdictIn>>,
    /// What the candidate judge's calls cost, as the runner measured it.
    #[serde(default)]
    cost_usd: Option<f64>,
}

/// The lines to try: validated, rounded to four places, and each once.
fn candidates(requested: Option<Vec<f64>>) -> Result<Vec<f64>, ApiError> {
    let mut lines = requested.unwrap_or_else(default_thresholds);
    if lines.is_empty() || lines.len() > MAX_TRIAL_CANDIDATES {
        return Err(ApiError::bad_request(format!(
            "thresholds must name between 1 and {MAX_TRIAL_CANDIDATES} pass lines"
        )));
    }
    if lines
        .iter()
        .any(|t| !(t.is_finite() && *t > 0.0 && *t <= 1.0))
    {
        return Err(ApiError::bad_request(
            "every threshold must be within (0, 1]",
        ));
    }
    for t in &mut lines {
        *t = (*t * 10_000.0).round() / 10_000.0;
    }
    lines.sort_by(f64::total_cmp);
    lines.dedup();
    Ok(lines)
}

pub(crate) async fn create_trials(
    State(st): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<CreateReq>,
) -> Result<Json<Value>, ApiError> {
    let p = authenticate(&st, &headers).await?;
    let s = load(
        &st,
        write_scope(&p, req.project_id.as_deref())?,
        &req.split_id,
    )
    .await?;
    match (req.judge, req.verdicts) {
        (Some(_), _) if req.thresholds.is_some() => {
            return Err(ApiError::bad_request(
                "a trial tries pass lines (`thresholds`) or a judge (`judge` with `verdicts`), \
                 not both",
            ))
        }
        (Some(judge), verdicts) => {
            let verdicts = verdicts.unwrap_or_default();
            return create_model_trial(&st, &s, &judge, verdicts, req.cost_usd).await;
        }
        (None, Some(_)) => {
            return Err(ApiError::bad_request(
                "`verdicts` need the `judge` that gave them",
            ))
        }
        (None, None) => {}
    }
    let lines = candidates(req.thresholds)?;
    let g = pairs_of(&st, &s).await?;
    let (line, train) = (g.rubric.threshold, g.half(SplitHalf::Train));

    let (mut trials, mut skipped) = (Vec::new(), Vec::new());
    for t in lines {
        let k = kappa_at(&train, line, t);
        // One class on a side: there is no agreement to rank, and a 0 would rank it.
        let Some(kappa) = k.kappa else {
            skipped.push(json!({ "threshold": t, "reason": "kappa_undefined" }));
            continue;
        };
        trials.push(JudgeTrial {
            id: new_id(),
            project_id: s.project_id.clone(),
            split_id: s.id.clone(),
            kind: JudgeTrialKind::Threshold,
            candidate: json!({ "threshold": t }),
            half: SplitHalf::Train,
            kappa,
            kappa_lo: k.kappa_lo,
            kappa_hi: k.kappa_hi,
            n: k.n,
            evidence: Some(json!({ "table": k.table })),
            cost_usd: Some(0.0),
            created_at: Timestamp::now(),
        });
    }
    let (store, rows) = (st.store.clone(), trials.clone());
    spawn_db(move || {
        for t in &rows {
            store.insert_judge_trial(t)?;
        }
        Ok(())
    })
    .await?;
    // Best first; among equals the line nearest the rubric's own, the smallest change.
    trials.sort_by(|a, b| {
        let near =
            |t: &JudgeTrial| (t.candidate["threshold"].as_f64().unwrap_or(line) - line).abs();
        b.kappa
            .total_cmp(&a.kappa)
            .then(near(a).total_cmp(&near(b)))
    });
    Ok(Json(json!({
        "split_id": s.id,
        "half": SplitHalf::Train,
        "rubric_threshold": line,
        "stock": s.train_stock,
        "trials": trials,
        "skipped": skipped,
        "unsealed": s.unsealed_at.is_some(),
    })))
}

#[derive(Deserialize)]
pub(crate) struct ListQuery {
    project: Option<String>,
    split_id: String,
}

pub(crate) async fn list_trials(
    State(st): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<ListQuery>,
) -> Result<Json<Value>, ApiError> {
    let p = authenticate(&st, &headers).await?;
    let s = load(
        &st,
        resolve_read_project(&p, q.project.as_deref())?,
        &q.split_id,
    )
    .await?;
    Ok(Json(
        json!({ "split_id": s.id, "trials": trials_of(&st, &s).await? }),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn candidates_are_validated_rounded_and_tried_once() {
        assert_eq!(candidates(None).ok().map(|c| c.len()), Some(10));
        let got = candidates(Some(vec![0.9, 0.5, 0.90001, 0.9])).ok();
        assert_eq!(got, Some(vec![0.5, 0.9]));
        for bad in [vec![], vec![0.0], vec![1.5], vec![f64::NAN], vec![0.5; 51]] {
            assert!(candidates(Some(bad)).is_err());
        }
    }
}
