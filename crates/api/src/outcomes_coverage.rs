//! `GET /v1/outcomes/coverage` (track residue, M32): how much of what a project served has an
//! outcome, what a policy makes of it, and whether the judge agrees with the world.
//!
//! One read for the page `lt outcomes status` prints. Nothing here writes: `settled` is what a
//! derive *would* decide now (the same survey the derive door runs), `derived` is what is actually
//! in the label ledger, and the two are reported separately because the gap between them is "you
//! have not derived yet".
//!
//! `hand_labels` is the count the whole track exists to make zero-compatible: a project can reach
//! a measured judge agreement with no label anybody typed.

use axum::{
    extract::{Query, State},
    http::HeaderMap,
    Json,
};
use lighttrack_core::time::Timestamp;
use serde::Deserialize;
use serde_json::{json, Value};

use lighttrack_core::{
    is_outcome_labeler, labeler_for, CalibrationRecord, Label, OutcomeFilter, OutcomePolicy,
    DEFAULT_RUBRIC_THRESHOLD,
};
use lighttrack_store::{EventFilter, Scope};

use crate::calibrations_compute::all_labels;
use crate::error::ApiError;
use crate::guards::{authenticate, resolve_read_project, NO_PROJECT_MSG};
use crate::outcomes_survey::{meaning_str, survey};
use crate::state::{spawn_db, AppState};

/// Calibrations read to find the newest outcome-sourced one per judge.
const CALIBRATION_PAGE: usize = 1000;

#[derive(Deserialize)]
pub(crate) struct CoverageQuery {
    project: Option<String>,
    /// The policy to read the outcomes under. Omitted = the project's most recently written one.
    policy: Option<String>,
    /// That policy's version. Omitted = the newest.
    version: Option<u32>,
}

pub(crate) async fn coverage(
    State(st): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<CoverageQuery>,
) -> Result<Json<Value>, ApiError> {
    let p = authenticate(&st, &headers).await?;
    let project = resolve_read_project(&p, q.project.as_deref())?
        .ok_or_else(|| ApiError::bad_request(NO_PROJECT_MSG))?;

    let (store, pid) = (st.store.clone(), project.clone());
    let policies = spawn_db(move || store.list_outcome_policies(Scope::Project(&pid))).await?;
    let policy = pick(&policies, q.policy.as_deref(), q.version)?;
    let mut names: Vec<&str> = policies.iter().map(|p| p.name.as_str()).collect();
    names.dedup();

    let (store, pid) = (st.store.clone(), project.clone());
    let (answers, signals) = spawn_db(move || {
        let success = EventFilter {
            status: Some("success".to_string()),
            with_total: true,
            ..Default::default()
        };
        let answers = store
            .list_events_filtered(Scope::Project(&pid), &success, 1)?
            .total
            .unwrap_or(0);
        let signals =
            store.count_outcomes_by_signal(Scope::Project(&pid), &OutcomeFilter::default())?;
        Ok((answers, signals))
    })
    .await?;
    let (labels, labels_truncated) = all_labels(&st, &project).await?;
    let hand_labels = labels
        .iter()
        .filter(|l| !is_outcome_labeler(&l.labeler))
        .count();

    let mut out = json!({
        "project_id": project,
        "policies": names,
        "policy": policy,
        "answers": answers,
        "outcomes": signals.iter().map(|s| s.count).sum::<u64>(),
        "signals": signals.iter().map(|s| json!({
            "signal": s.signal,
            "count": s.count,
            "meaning": policy.map(|p| meaning_str(&p.rule, &s.signal)),
        })).collect::<Vec<_>>(),
        "hand_labels": hand_labels,
        "outcome_trust_mode": st.outcome_trust.as_str(),
        "truncated": labels_truncated,
    });
    let Some(policy) = policy.cloned() else {
        return Ok(Json(out));
    };

    let (store, pol) = (st.store.clone(), policy.clone());
    let (s, calibrations) = spawn_db(move || {
        let s = survey(store.as_ref(), &pol.project_id, &pol.rule, Timestamp::now())?;
        let c = store.list_calibrations(Scope::Project(&pol.project_id), CALIBRATION_PAGE, None)?;
        Ok((s, c))
    })
    .await?;
    let labeler = labeler_for(&policy.name, policy.version);
    let derived: Vec<&Label> = labels.iter().filter(|l| l.labeler == labeler).collect();
    let derived_pass = derived
        .iter()
        .filter(|l| l.passed(DEFAULT_RUBRIC_THRESHOLD))
        .count();
    out["answers_with_outcomes"] = json!(s.answers_with_outcomes);
    out["settled"] = json!(s.settled());
    out["settled_pass"] = json!(s.passes());
    out["settled_fail"] = json!(s.settled() - s.passes());
    out["pending"] = json!(s.pending);
    out["no_signal"] = json!(s.no_signal);
    out["unusable"] = json!(s.unusable);
    out["unusable_reasons"] = json!(s.unusable_reasons);
    out["unresolved"] = json!(s.unresolved);
    out["ambiguous"] = json!(s.ambiguous);
    out["derived"] = json!({
        "labeler": labeler,
        "labels": derived.len(),
        "pass": derived_pass,
        "fail": derived.len() - derived_pass,
    });
    out["agreement"] = json!(agreement_rows(&calibrations, &labeler));
    out["truncated"] = json!(labels_truncated || s.truncated);
    Ok(Json(out))
}

/// The policy a coverage read is about: the named one (a 404 when it does not exist), or the
/// project's most recently written. `None` only for a project with no policy at all, which is a
/// state worth showing rather than refusing — outcomes can arrive before anyone decides what they
/// mean.
fn pick<'a>(
    policies: &'a [OutcomePolicy],
    name: Option<&str>,
    version: Option<u32>,
) -> Result<Option<&'a OutcomePolicy>, ApiError> {
    let newest_of = |n: &str| {
        policies
            .iter()
            .filter(|p| p.name == n && version.is_none_or(|v| p.version == v))
            .max_by_key(|p| p.version)
    };
    match name.map(str::trim).filter(|n| !n.is_empty()) {
        Some(n) => newest_of(n).map(Some).ok_or_else(|| {
            let which = version.map(|v| format!(" v{v}")).unwrap_or_default();
            ApiError::not_found(format!("no outcome policy '{n}'{which} in this project"))
        }),
        None => Ok(policies
            .iter()
            .max_by_key(|p| p.created_at)
            .and_then(|p| newest_of(&p.name))),
    }
}

/// The newest calibration measured against this policy version's labels, per judge, rubric and
/// dimension — with the sentence the status page prints: how many of the answers the world
/// corrected did the judge pass anyway.
fn agreement_rows(calibrations: &[CalibrationRecord], labeler: &str) -> Vec<Value> {
    let mut seen: Vec<(&str, Option<&str>, Option<&str>)> = Vec::new();
    let mut rows = Vec::new();
    // `list_calibrations` is newest first, so the first of each key is the one that stands.
    for c in calibrations {
        if c.label_source.as_deref() != Some(labeler) {
            continue;
        }
        let key = (
            c.judge.as_str(),
            c.rubric_id.as_deref(),
            c.dimension.as_deref(),
        );
        if seen.contains(&key) {
            continue;
        }
        seen.push(key);
        let corrected = judge_passes_of_corrected(c);
        rows.push(json!({
            "judge": c.judge,
            "rubric_id": c.rubric_id,
            "dimension": c.dimension,
            "kappa": c.kappa,
            "n": c.n,
            "kappa_bar": c.kappa_bar,
            "judge_passes_corrected": corrected.map(|(k, _)| k),
            "corrected": corrected.map(|(_, m)| m),
            "trust": c.trust().as_str(),
            "reasons": c.trust_reasons(),
            "label_source": c.label_source,
            "calibration_id": c.id,
            "created_at": c.created_at,
        }));
    }
    rows
}

/// `(k, m)`: of the `m` answers the outcome labels failed, the judge passed `k`.
///
/// Recovered from the record's evidence rather than stored: with `a` = both pass,
/// `agreement·n = a + (n − human_pass − judge_pass + a)`, so `a` follows from the four numbers a
/// server-computed record carries, and `k = judge_pass − a`. `None` when the record carries no
/// raw agreement (a client-claimed one).
pub(crate) fn judge_passes_of_corrected(c: &CalibrationRecord) -> Option<(u32, u32)> {
    let e = c.evidence.as_ref()?;
    let n = c.n as i64;
    let agree = (e.agreement? * n as f64).round() as i64;
    let both_pass = (agree + e.human_pass as i64 + e.judge_pass as i64 - n) / 2;
    let k = e.judge_pass as i64 - both_pass;
    (0..=e.human_fail as i64)
        .contains(&k)
        .then_some((k as u32, e.human_fail))
}

#[cfg(test)]
mod tests {
    use super::*;
    use lighttrack_core::CalibrationEvidence;

    /// Lab #1's published confusion: 98 both pass, 21 judge-pass on a corrected answer, 2 judge-fail
    /// on an accepted one, 23 both fail.
    #[test]
    fn the_corrected_count_is_recovered_from_the_evidence() {
        let mut e = CalibrationEvidence::from_counts(144, 100, 119);
        e.agreement = Some(121.0 / 144.0);
        let mut c = CalibrationRecord {
            id: "c".into(),
            project_id: "p".into(),
            judge: "j".into(),
            rubric_id: None,
            dataset_id: None,
            dataset_version: None,
            kappa: 0.572,
            pearson: 0.0,
            mae: 0.0,
            rmse: 0.0,
            n: 144,
            kappa_bar: 0.6,
            trusted: false,
            provenance: Default::default(),
            dimension: None,
            evidence: Some(e),
            kappa_lo: None,
            kappa_hi: None,
            session_id: None,
            label_source: Some("outcome:github-labels@v1".into()),
            created_at: Timestamp::now(),
        };
        assert_eq!(judge_passes_of_corrected(&c), Some((21, 44)));
        let rows = agreement_rows(std::slice::from_ref(&c), "outcome:github-labels@v1");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["judge_passes_corrected"], 21);
        assert!(agreement_rows(std::slice::from_ref(&c), "outcome:other@v1").is_empty());
        // No raw agreement reported: the split is not recoverable, and is not invented.
        c.evidence.as_mut().expect("evidence").agreement = None;
        assert_eq!(judge_passes_of_corrected(&c), None);
    }
}
