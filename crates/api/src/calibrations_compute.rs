//! `POST /v1/calibrations/compute` — a calibration the server measures itself (WP7).
//!
//! `POST /v1/calibrations` stores a κ some client computed; the server never saw the pairs, so the
//! record is a claim. This door pairs a judge's **stored** verdicts with **stored** human labels on
//! the same subjects, on the
//! overall verdict or on one named rubric dimension, binarizes both sides at `threshold`, and
//! computes n, the per-class counts, κ, Pearson, MAE, RMSE, bias and raw agreement itself. The
//! record it writes is `provenance: server_computed`, and its `trusted` is the full trust rule.
//!
//! Two things the caller does not get to choose. The judge is matched and recorded under its
//! canonical `provider/model` key, the one a gate looks up. And the **overall** verdict of a stored
//! rubric is binarized at that rubric's own pass threshold: the gate decides pass and fail at that
//! line, so a κ measured at any other line certifies a decision the gate never makes. A foreign
//! `threshold` is a 400 (`threshold_not_rubric`) unless `dry_run`, which records nothing.
//!
//! A subject is an event (`event:<id>` labels) or a verdict itself (`score:<id>` labels, which is
//! how a benchmark cell is labelled). Every record gets a 95% interval on κ, resampled by case,
//! and the best rule with no model on the same pairs ([`crate::calibration_baseline`]).
//!
//! Nothing that could not be paired is folded in as a zero: every skipped row is counted by reason
//! (`skips`), so a dimension calibration over legacy verdicts that carry no breakdown reads as
//! "measured nothing" rather than as a judge regression.

use axum::{extract::State, http::HeaderMap, Json};
use serde::Deserialize;
use serde_json::{json, Value};

use lighttrack_core::{
    agreement, canonical_judge_key, pair_for_calibration, CalibrationProvenance, CalibrationRecord,
    Label, LabelFilter, LabelSource, PairSpec, Score, DEFAULT_RUBRIC_THRESHOLD,
};
use lighttrack_store::ScoreFilter;

use crate::baseline_view;
use crate::calibration_baseline::{self, Measured};
use crate::calibration_interval::{interval_pairs, owners_of};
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
    /// The judge, as `[provider/]model`. Matched against verdicts' `scored_by` under the canonical
    /// `provider/model` key and under this exact spelling; recorded under the canonical key.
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
    /// Pass threshold both sides are binarized at (0..1). For the overall verdict of a stored
    /// rubric this is the rubric's own threshold and may be omitted; a different value is refused
    /// unless `dry_run`. Otherwise default 0.7.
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
    let spelled = req.judge.trim().to_string();
    if spelled.is_empty() {
        return Err(ApiError::bad_request("judge is required"));
    }
    let judge = canonical_judge_key(&spelled);
    if let Some(t) = req.threshold {
        if !(t.is_finite() && t > 0.0 && t <= 1.0) {
            return Err(ApiError::bad_request("threshold must be within (0, 1]"));
        }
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

    let threshold = bound_threshold(
        &st,
        &project,
        rubric_id.as_deref(),
        dimension.as_deref(),
        req.threshold,
        req.dry_run,
    )
    .await?;

    let filter = ScoreFilter {
        rubric_id: rubric_id.clone(),
        kind,
        scored_by: Some(judge.clone()),
        // Not narrowed by dimension here: a verdict without the breakdown is counted as skipped
        // (`verdict_missing_dimension`) rather than silently absent from the denominator.
        dimension: None,
    };
    let (store, pid, canonical) = (st.store.clone(), project.clone(), judge.clone());
    let scores: Vec<Score> = spawn_db(move || {
        let scope = || Some(pid.as_str()).into();
        let mut scores = store.list_scores_filtered(scope(), &filter, MAX_VERDICTS)?;
        // Verdicts written under the caller's own spelling (a bare `opus` posted by a client)
        // are the same judge's; a verdict has one `scored_by`, so the two reads are disjoint.
        if spelled != canonical {
            let verbatim = ScoreFilter {
                scored_by: Some(spelled),
                ..filter
            };
            scores.extend(store.list_scores_filtered(scope(), &verbatim, MAX_VERDICTS)?);
        }
        Ok(scores)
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
    // The 95% interval on κ, resampled by case. The server holds the pairs, so it can say how far
    // the point could move; a measurement too thin or too one-sided to resample carries none.
    let owners = owners_of(&st, &project, rubric_id.as_deref(), &paired).await?;
    let grouped = interval_pairs(&paired, &owners, threshold);
    if let Some((lo, hi)) = lighttrack_core::kappa_interval::bootstrap_interval(&grouped, None) {
        (rec.kappa_lo, rec.kappa_hi) = (Some(lo), Some(hi));
    }
    // The best rule with no model on the same pairs. Evidence beside κ: `trusted` never reads it.
    let cells = calibration_baseline::cells(&grouped, &paired, &scores);
    let of = Measured {
        project: &project,
        rubric_id: rubric_id.as_deref(),
        dimension: rec.dimension.as_deref(),
        threshold,
        owners: &owners,
        strata: None,
    };
    let baseline = calibration_baseline::measure(&st, &of, &cells).await;
    if let Some(e) = rec.evidence.as_mut() {
        e.baseline = baseline;
    }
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
    if let Some(interval) = rec.interval() {
        out["interval"] = json!(interval);
    }
    if let Some(b) = baseline_view::view(&st, &rec).await {
        out["baseline"] = json!(b);
    }
    out["calibration"] = calibration_response(&rec)?;
    Ok(Json(out))
}

/// The pass line both sides are binarized at.
///
/// For the overall verdict of a rubric this server stores, that is the rubric's own threshold: an
/// omitted `threshold` takes it, and a different one is refused, because the record would certify
/// a pass line the gate does not use. `dry_run` may still ask "what would κ be at 0.9", since it
/// records nothing. A dimension has no stored pass line, and a rubric id this server holds no row
/// for (a freeform contract digest, an external id) has none it can read, so both keep the
/// caller's value or the default.
async fn bound_threshold(
    st: &AppState,
    project: &str,
    rubric_id: Option<&str>,
    dimension: Option<&str>,
    requested: Option<f64>,
    dry_run: bool,
) -> Result<f64, ApiError> {
    let fallback = requested.unwrap_or(DEFAULT_RUBRIC_THRESHOLD);
    let (Some(rid), None) = (rubric_id, dimension) else {
        return Ok(fallback);
    };
    let (store, pid, rid) = (st.store.clone(), project.to_string(), rid.to_string());
    let rubric = spawn_db(move || store.get_rubric(Some(pid.as_str()).into(), &rid)).await?;
    let Some(rubric) = rubric else {
        return Ok(fallback);
    };
    match requested {
        Some(t) if (t - rubric.threshold).abs() > 1e-9 && !dry_run => {
            Err(ApiError::bad_request(format!(
                "threshold_not_rubric: rubric '{}' passes at {}, and the gate reads the overall \
                 verdict at that line; a calibration at {t} would certify a pass line the gate \
                 never uses. Omit `threshold`, or send `dry_run: true` to see the figure without \
                 recording it",
                rubric.id, rubric.threshold
            )))
        }
        Some(t) if dry_run => Ok(t),
        _ => Ok(rubric.threshold),
    }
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

/// [`all_labels`] with only the labels people entered ([`LabelSource::Human`]). Every statistic
/// that is not explicitly outcome-sourced reads this — a label sprint's κ, the corrected rate,
/// the forge's split — so an outcome policy's derived labels can never enter one by being newer
/// or by sitting on the same subject. The bool still says the page cap was hit.
pub(crate) async fn human_labels(
    st: &AppState,
    project: &str,
) -> Result<(Vec<Label>, bool), ApiError> {
    let (labels, truncated) = all_labels(st, project).await?;
    let human = labels
        .into_iter()
        .filter(|l| LabelSource::Human.admits(&l.labeler))
        .collect();
    Ok((human, truncated))
}

#[cfg(test)]
#[path = "tests_calibrations_compute.rs"]
mod tests;
