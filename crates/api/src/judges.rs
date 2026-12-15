//! `GET /v1/judges/trust`, and the trust lookup every gate makes (M11).
//!
//! Before this module, "is this judge calibrated for this rubric?" had no answer a gate could ask
//! for: κ reached stdout and exit code 5 on whoever ran `lt-runner calibrate`, so
//! [`decide_gate`](crate::benchmarks::decide_gate) and
//! [`gate_promotion`](crate::prompts_gate::gate_promotion) both promoted without ever consulting it.
//! That is the uncalibrated gate — a green badge that means "the judge said so" and nothing about
//! whether the judge is worth believing.
//!
//! The verdict is three-valued and `unknown` is not `untrusted`: a judge nobody has measured has
//! taken no check, not failed one. A project that wants the absence to block says so explicitly
//! with [`Project::require_trusted_judge`].

use axum::{
    extract::{Query, State},
    http::HeaderMap,
    Json,
};
use serde::Deserialize;

use lighttrack_core::{
    canonical_judge_key, CalibrationRecord, JudgeTrust, JudgeTrustVerdict, Project,
};

use crate::baseline_view::TrustAnswer;
use crate::error::ApiError;
use crate::guards::{authenticate, resolve_read_project, NO_PROJECT_MSG};
use crate::state::{spawn_db, AppState};

#[derive(Deserialize)]
pub(crate) struct TrustParams {
    project: Option<String>,
    /// The rubric being gated on. Omitted = the freeform (rubric-less) judge, which is a different
    /// question and never answers for a rubric.
    rubric_id: Option<String>,
    judge: String,
    /// One rubric dimension (WP7). Omitted = the overall verdict; a dimension's trust never
    /// answers for the overall verdict, nor the reverse.
    dimension: Option<String>,
    /// `human` (default) or `outcome` (M32): which labels the answer's `trust` was measured
    /// against. `outcome` asks for the outcome-sourced verdict outright, whatever the server's
    /// `LIGHTTRACK_OUTCOME_TRUST` mode; either way `label_source` names the one that answered.
    source: Option<String>,
}

/// The trust of one `(project, rubric, judge)` triple, with the record that decided it and that
/// record's no-model baseline.
pub(crate) async fn judge_trust(
    State(st): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<TrustParams>,
) -> Result<Json<TrustAnswer>, ApiError> {
    let p = authenticate(&st, &headers).await?;
    let project = resolve_read_project(&p, q.project.as_deref())?
        .ok_or_else(|| ApiError::bad_request(NO_PROJECT_MSG))?;
    if q.judge.trim().is_empty() {
        return Err(ApiError::bad_request("judge is required"));
    }
    let dimension = q.dimension.as_deref().filter(|d| !d.is_empty());
    let outcome_only = match q.source.as_deref().map(str::trim) {
        None | Some("") | Some("human") => false,
        Some("outcome") => true,
        Some(other) => {
            return Err(ApiError::bad_request(format!(
                "source must be 'human' or 'outcome', got '{other}'"
            )))
        }
    };
    let v = lookup_dimension(&st, &project, q.rubric_id.as_deref(), &q.judge, dimension).await?;
    let v = if outcome_only { outcome_sourced(v) } else { v };
    Ok(Json(TrustAnswer::of(&st, v).await))
}

/// The answer to `source=outcome`: the outcome-sourced verdict as `trust`, or `unknown` when no
/// outcome-sourced calibration exists. `outcome_trust` stays attached, so the two reads of the
/// same judge differ only in which verdict is on top.
fn outcome_sourced(v: JudgeTrustVerdict) -> JudgeTrustVerdict {
    let mut out = JudgeTrustVerdict::unknown();
    if let Some(o) = &v.outcome_trust {
        out.trust = o.trust;
        out.reasons = o.reasons.clone();
        out.calibration = o.calibration.clone();
        out.label_source = Some(o.label_source.clone());
    }
    out.outcome_trust = v.outcome_trust;
    out
}

/// The lookup a gate makes. Errors propagate rather than degrading to `unknown`: a backend that
/// cannot answer must produce a 501, because silently reporting "nobody has measured this" would
/// turn a capability gap into a permanent policy verdict.
///
/// Gates judge the overall verdict, so this is always the overall (`dimension IS NULL`) record.
pub(crate) async fn lookup(
    st: &AppState,
    project: &str,
    rubric_id: Option<&str>,
    judge: &str,
) -> Result<JudgeTrustVerdict, ApiError> {
    lookup_dimension(st, project, rubric_id, judge, None).await
}

/// [`lookup`] for one dimension (or the overall verdict with `None`). The verdict is re-derived
/// from the record's evidence on read ([`JudgeTrustVerdict::from_record`]), so a stored badge the
/// current rule does not support reads `untrusted` with its reasons.
///
/// The judge is looked up under its **canonical** `provider/model` key, which is how the runner
/// and the server-computed door write it: a benchmark that names a bare `claude-haiku-4-5` used to
/// ask for that exact string and never find the record under `anthropic/claude-haiku-4-5`. A
/// record stored under the caller's own spelling (a client-posted calibration may use one) is
/// still found; when both exist the newer measurement answers.
pub(crate) async fn lookup_dimension(
    st: &AppState,
    project: &str,
    rubric_id: Option<&str>,
    judge: &str,
    dimension: Option<&str>,
) -> Result<JudgeTrustVerdict, ApiError> {
    let store = st.store.clone();
    let (project, rubric_id, judge, dimension) = (
        project.to_string(),
        rubric_id.map(str::to_string),
        judge.to_string(),
        dimension.map(str::to_string),
    );
    let (human, outcome) = spawn_db(move || {
        let (r, d) = (rubric_id.as_deref(), dimension.as_deref());
        let canonical = canonical_judge_key(&judge);
        let spellings: Vec<&str> = if canonical == judge {
            vec![&canonical]
        } else {
            vec![&canonical, &judge]
        };
        let mut human = None;
        for j in &spellings {
            human = newer(human, store.latest_calibration(&project, r, j, d)?);
        }
        // Unlike the human lookup above, a backend with no outcome ledger is not an error here:
        // it cannot hold an outcome-sourced calibration, so "none" is the true answer, and
        // failing would turn every gate on that backend into a 501 over a surface it never had.
        let mut outcome = None;
        for j in &spellings {
            match store.latest_outcome_calibration(&project, r, j, d) {
                Ok(rec) => outcome = newer(outcome, rec),
                Err(lighttrack_store::StoreError::Unsupported(_)) => break,
                Err(e) => return Err(e),
            }
        }
        Ok((human, outcome))
    })
    .await?;
    Ok(JudgeTrustVerdict::from_record(human).with_outcome(outcome, st.outcome_trust.gates()))
}

/// The more recent of two records of one judge found under two spellings.
fn newer(a: Option<CalibrationRecord>, b: Option<CalibrationRecord>) -> Option<CalibrationRecord> {
    match (a, b) {
        (Some(a), Some(b)) => Some(if b.created_at > a.created_at { b } else { a }),
        (a, b) => a.or(b),
    }
}

/// The project row a gate needs to read its policy off. `None` when there is no such project — a
/// deployment can gate a benchmark whose project row was never created, and that is not a policy
/// opt-in.
pub(crate) async fn load_project(st: &AppState, pid: &str) -> Result<Option<Project>, ApiError> {
    let store = st.store.clone();
    let id = pid.to_string();
    spawn_db(move || store.get_project(&id)).await
}

/// Whether this project's policy refuses to promote on `trust`, and the message it refuses with.
///
/// Kept as a pure function of `(policy, trust)` so the rule is testable without a router, and so
/// both gates refuse with the same words — a gate that blocks with a different explanation than its
/// sibling is a gate people learn to ignore.
pub(crate) fn policy_block(project: Option<&Project>, v: &JudgeTrustVerdict) -> Option<String> {
    let require = project.map(|p| p.require_trusted_judge).unwrap_or(false);
    if !require || !v.trust.blocks_under_policy() {
        return None;
    }
    Some(match (v.trust, v.calibration.as_ref()) {
        (JudgeTrust::Untrusted, Some(c)) => format!(
            "the project requires a trusted judge, and '{}' is not trusted for this rubric: \
             κ {:.3} (bar {:.3}) over n={} (measured {}): {}",
            c.judge,
            c.kappa,
            c.kappa_bar,
            c.n,
            c.created_at.format("%Y-%m-%d"),
            v.reasons.join("; ")
        ),
        _ => "the project requires a trusted judge, and this judge has never been calibrated for \
              this rubric — run `lt-runner calibrate` against a labelled set first, or clear \
              `require_trusted_judge` on the project"
            .to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use lighttrack_core::time::Timestamp;
    use lighttrack_core::Redaction;

    fn project(require: bool) -> Project {
        Project {
            id: "p".into(),
            name: "p".into(),
            enabled: true,
            redaction: Redaction::default(),
            collective_opt_in: false,
            require_trusted_judge: require,
            created_at: Timestamp::now(),
            archived_at: None,
        }
    }

    fn untrusted() -> JudgeTrustVerdict {
        JudgeTrustVerdict::from_record(Some(CalibrationRecord {
            id: "c".into(),
            project_id: "p".into(),
            judge: "anthropic/haiku".into(),
            rubric_id: Some("rb".into()),
            dataset_id: None,
            dataset_version: None,
            kappa: 0.1,
            pearson: 0.2,
            mae: 0.3,
            rmse: 0.4,
            n: 12,
            kappa_bar: 0.6,
            trusted: false,
            provenance: Default::default(),
            dimension: None,
            evidence: None,
            kappa_lo: None,
            kappa_hi: None,
            session_id: None,
            label_source: None,
            created_at: Timestamp::now(),
        }))
    }

    /// A project that has not opted in is never blocked — the flag is off by default precisely so
    /// an upgrade does not start refusing promotions that were passing yesterday.
    #[test]
    fn the_policy_is_off_until_a_project_turns_it_on() {
        assert!(policy_block(None, &untrusted()).is_none());
        assert!(policy_block(Some(&project(false)), &untrusted()).is_none());
        assert!(policy_block(Some(&project(false)), &JudgeTrustVerdict::unknown()).is_none());
    }

    /// Both non-trusted answers block, and each says which one it was: "never calibrated" and
    /// "calibrated and failed" need different fixes.
    #[test]
    fn both_untrusted_and_unknown_block_but_explain_themselves_differently() {
        let p = project(true);
        let failed = policy_block(Some(&p), &untrusted()).expect("untrusted blocks");
        assert!(failed.contains("not trusted"), "{failed}");
        assert!(failed.contains("n=12"), "{failed}");

        let never = policy_block(Some(&p), &JudgeTrustVerdict::unknown()).expect("unknown blocks");
        assert!(never.contains("never been calibrated"), "{never}");
        assert!(never.contains("require_trusted_judge"), "{never}");
    }

    #[test]
    fn a_trusted_judge_is_never_blocked() {
        let mut v = untrusted();
        if let Some(c) = v.calibration.as_mut() {
            c.trusted = true;
            c.kappa = 0.9;
            c.n = 40;
            c.evidence = Some(lighttrack_core::CalibrationEvidence::from_counts(
                40, 20, 20,
            ));
        }
        let v = JudgeTrustVerdict::from_record(v.calibration);
        assert_eq!(v.trust, JudgeTrust::Trusted);
        assert!(policy_block(Some(&project(true)), &v).is_none());
    }
}
