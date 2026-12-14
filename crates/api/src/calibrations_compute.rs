//! `POST /v1/calibrations/compute` — a calibration the server measures itself (WP7).
//!
//! `POST /v1/calibrations` stores a κ some client computed; the server never saw the pairs, so the
//! record is a claim. This door pairs a judge's **stored** verdicts with **stored** human labels on
//! the same subjects (an event: a per-call verdict's event, or a trace verdict's root span), on the
//! overall verdict or on one named rubric dimension, binarizes both sides at `threshold`, and
//! computes n, the per-class counts, κ, Pearson, MAE, RMSE, bias and raw agreement itself. The
//! record it writes is `provenance: server_computed`, and its `trusted` is the full trust rule.
//!
//! Nothing that could not be paired is folded in as a zero: every skipped row is counted by reason
//! (`skips`), so a dimension calibration over legacy verdicts that carry no breakdown reads as
//! "measured nothing" rather than as a judge regression.

use axum::{extract::State, http::HeaderMap, Json};
use serde::Deserialize;
use serde_json::{json, Value};

use lighttrack_core::{
    agreement, pair_for_calibration, CalibrationProvenance, CalibrationRecord, Label, LabelFilter,
    LabelSource, PairSpec, Score, DEFAULT_RUBRIC_THRESHOLD,
};
use lighttrack_store::ScoreFilter;

use crate::error::ApiError;
use crate::guards::authenticate;
use crate::labels::{calibration_response, write_project};
use crate::state::{spawn_db, AppState};

/// Most verdicts one computation reads. A judge with more history than this is measured on its
/// newest verdicts, and the response says so (`truncated`).
const MAX_VERDICTS: usize = 10_000;
/// Label pages of [`LabelFilter::MAX_LIMIT`] read at most.
const MAX_LABEL_PAGES: usize = 20;

#[derive(Deserialize)]
pub(crate) struct ComputeReq {
    #[serde(default)]
    project_id: Option<String>,
    /// The judge, exactly as its verdicts' `scored_by` reads (`opus`, `anthropic/claude-haiku-4-5`).
    judge: String,
    /// Only verdicts judged under this rubric (`scores.rubric_id`); also the record's rubric, and
    /// only labels formed under it (or under none) are eligible. Omitted = verdicts of any rubric,
    /// recorded as the freeform calibration, paired with rubric-less labels only.
    #[serde(default)]
    rubric_id: Option<String>,
    /// Only verdicts of this kind (`trace`, `freeform`, …).
    #[serde(default)]
    kind: Option<String>,
    /// One rubric dimension (`containment`) on both sides; omitted = the overall verdict.
    #[serde(default)]
    dimension: Option<String>,
    /// Pass threshold both sides are binarized at (0..1). Default 0.7.
    #[serde(default)]
    threshold: Option<f64>,
    /// κ bar; raised to the 0.6 floor if lower. Default 0.6.
    #[serde(default)]
    kappa_bar: Option<f64>,
    /// Compute and answer without recording.
    #[serde(default)]
    dry_run: bool,
    /// Which labels to measure against (M32): `human` (the default: every label a policy did not
    /// derive) or `outcome:<policy>[@v<n>]` (one policy version's derived labels; no version = the
    /// newest). The two are never mixed in one kappa.
    #[serde(default)]
    label_source: Option<String>,
}

pub(crate) async fn compute_calibration(
    State(st): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<ComputeReq>,
) -> Result<Json<Value>, ApiError> {
    let p = authenticate(&st, &headers).await?;
    // The same door as `POST /v1/calibrations`: this writes the row every gate reads.
    let project = write_project(&p, req.project_id.as_deref())?;
    let judge = req.judge.trim().to_string();
    if judge.is_empty() {
        return Err(ApiError::bad_request("judge is required"));
    }
    let threshold = req.threshold.unwrap_or(DEFAULT_RUBRIC_THRESHOLD);
    if !(threshold.is_finite() && threshold > 0.0 && threshold <= 1.0) {
        return Err(ApiError::bad_request("threshold must be within (0, 1]"));
    }
    let kappa_bar = req
        .kappa_bar
        .unwrap_or(lighttrack_core::calibration_record::KAPPA_BAR_FLOOR);
    if !kappa_bar.is_finite() {
        return Err(ApiError::bad_request("kappa_bar must be a finite number"));
    }
    let nonblank = |v: Option<String>| v.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    let (rubric_id, dimension, kind) = (
        nonblank(req.rubric_id),
        nonblank(req.dimension),
        nonblank(req.kind),
    );

    let filter = ScoreFilter {
        rubric_id: rubric_id.clone(),
        kind,
        scored_by: Some(judge.clone()),
        // Not narrowed by dimension here: a verdict without the breakdown is counted as skipped
        // (`verdict_missing_dimension`) rather than silently absent from the denominator.
        dimension: None,
    };
    let (store, pid) = (st.store.clone(), project.clone());
    let scores: Vec<Score> = spawn_db(move || {
        store.list_scores_filtered(Some(pid.as_str()).into(), &filter, MAX_VERDICTS)
    })
    .await?;
    let source = label_source(&st, &project, req.label_source.as_deref()).await?;
    let (labels, labels_truncated) = all_labels(&st, &project).await?;
    // The partition, before anything is paired: `pair_for_calibration` keeps the newest label per
    // subject whoever wrote it, so a derived label and a hand label on the same answer would
    // otherwise shadow each other by timestamp.
    let labels: Vec<Label> = labels
        .into_iter()
        .filter(|l| source.admits(&l.labeler))
        .collect();

    let spec = PairSpec {
        dimension: dimension.clone(),
        rubric_id: rubric_id.clone(),
    };
    let paired = pair_for_calibration(&scores, &labels, &spec);
    let a = agreement(&paired.pairs, threshold, kappa_bar);
    let human_fail = (a.n as u32).saturating_sub(a.human_pass);
    let judge_fail = (a.n as u32).saturating_sub(a.judge_pass);
    let mut out = json!({
        "project_id": project,
        "judge": judge,
        "rubric_id": rubric_id,
        "dimension": dimension,
        "provenance": CalibrationProvenance::ServerComputed.as_str(),
        "label_source": source.to_wire(),
        "metrics": {
            "n": a.n, "kappa": a.cohen_kappa, "pearson": a.pearson, "mae": a.mae, "rmse": a.rmse,
            "bias": a.bias, "agreement": a.agreement_rate,
            "human_pass": a.human_pass, "human_fail": human_fail,
            "judge_pass": a.judge_pass, "judge_fail": judge_fail,
            "threshold": a.threshold, "kappa_bar": a.kappa_bar,
        },
        "skips": paired.skips,
        "scanned": { "verdicts": scores.len(), "labels": labels.len() },
        "truncated": scores.len() >= MAX_VERDICTS || labels_truncated,
        "dry_run": req.dry_run,
    });
    if let Some(d) = &a.degenerate {
        out["metrics"]["degenerate"] = json!(d);
    }

    // κ undefined (no pairs, or one class on a side): there is no measurement to store or trust.
    let Some(mut rec) =
        CalibrationRecord::from_agreement(&project, &judge, rubric_id.as_deref(), &a)
    else {
        out["recorded"] = json!(false);
        out["trust"] = json!("unknown");
        out["trust_reasons"] = json!([format!(
            "insufficient_n: nothing measurable ({})",
            a.degenerate.as_deref().unwrap_or("no pairs")
        )]);
        return Ok(Json(out));
    };
    rec.provenance = CalibrationProvenance::ServerComputed;
    rec.dimension = dimension;
    rec.label_source = source.stored();
    rec.recompute_trusted();
    if let Some(why) = rec.refusal() {
        return Err(ApiError::bad_request(why));
    }
    if !req.dry_run {
        let (store, r2) = (st.store.clone(), rec.clone());
        spawn_db(move || store.insert_calibration(&r2)).await?;
    }
    out["recorded"] = json!(!req.dry_run);
    out["trust"] = json!(rec.trust().as_str());
    out["trust_reasons"] = json!(rec.trust_reasons());
    out["low_n"] = json!(rec.low_n());
    out["calibration"] = calibration_response(&rec)?;
    Ok(Json(out))
}

/// The label source a request names, with an unversioned `outcome:<policy>` pinned to that
/// policy's newest version — so the record says exactly which labels it was measured against, and
/// a later version of the policy cannot retroactively become what an old kappa meant.
async fn label_source(
    st: &AppState,
    project: &str,
    wire: Option<&str>,
) -> Result<LabelSource, ApiError> {
    let source = LabelSource::parse(wire.unwrap_or("human")).map_err(ApiError::bad_request)?;
    let LabelSource::Outcome { policy, version } = source else {
        return Ok(source);
    };
    let found = crate::outcome_policies::resolve(st, project, &policy, version).await?;
    Ok(LabelSource::Outcome {
        policy,
        version: Some(found.version),
    })
}

/// Every label in the project, newest first, up to [`MAX_LABEL_PAGES`] pages. The bool says the
/// cap was hit.
pub(crate) async fn all_labels(
    st: &AppState,
    project: &str,
) -> Result<(Vec<Label>, bool), ApiError> {
    let mut out: Vec<Label> = Vec::new();
    let mut cursor: Option<String> = None;
    for _ in 0..MAX_LABEL_PAGES {
        let filter = LabelFilter {
            project: Some(project.to_string()),
            limit: LabelFilter::MAX_LIMIT,
            cursor: cursor.clone(),
            ..Default::default()
        };
        let store = st.store.clone();
        let page = spawn_db(move || store.list_labels(&filter)).await?;
        let full = page.len() >= LabelFilter::MAX_LIMIT;
        cursor = page.last().map(|l| {
            lighttrack_store::codec::encode_event_cursor(
                &lighttrack_store::codec::fmt_ts(l.created_at),
                &l.id,
            )
        });
        out.extend(page);
        if !full {
            return Ok((out, false));
        }
    }
    Ok((out, true))
}

#[cfg(test)]
#[path = "tests_calibrations_compute.rs"]
mod tests;
