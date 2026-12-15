//! The evidence column of the coverage report, and the link from a benchmark to the use case it
//! certifies.
//!
//! A declared use case with no benchmark is a *finding*, never a refusal: every declared row
//! carries an `evidence` object whose `state` is `none`, `fresh` or `stale`, with every key always
//! present (nulls where there is nothing to say) so a consumer cannot mistake an absent key for an
//! absent fact.

use std::collections::HashMap;

use axum::{
    extract::{Path, State},
    http::HeaderMap,
    Json,
};
use lighttrack_core::time::Timestamp;
use serde::Serialize;

use lighttrack_core::use_case::validate_key;
use lighttrack_core::{
    age_days, assess_models, is_stale, Benchmark, ModelAgreement, UseCase,
    DEFAULT_EVIDENCE_MAX_AGE_DAYS,
};
use lighttrack_store::UseCaseEvidenceRow;

use crate::error::ApiError;
use crate::guards::{authenticate, resolve_read_project};
use crate::state::{spawn_db, AppState};

/// Longest `max_age_days` a request may ask for (ten years): a threshold that large is "never
/// stale", which should be a deliberate choice rather than an overflow.
const MAX_AGE_DAYS_CEILING: i64 = 3650;

/// What the newest finished benchmark run says about one declared use case.
#[derive(Debug, Serialize, PartialEq)]
pub(crate) struct EvidenceView {
    /// `none` (nothing certifies it), `fresh` (a run within the threshold) or `stale` (the newest
    /// run is older than the threshold, so it no longer reads as coverage).
    state: &'static str,
    /// Why there is no evidence: `no_benchmark` or `no_finished_run`. Null otherwise.
    reason: Option<&'static str>,
    detail: String,
    benchmark_id: Option<String>,
    benchmark_name: Option<String>,
    run_id: Option<String>,
    /// The runner's verdict for the run (`passed`, `regressed`, `no_baseline`, `partial`, ...).
    status: Option<String>,
    mean_score: Option<f64>,
    pass_rate: Option<f64>,
    run_at: Option<Timestamp>,
    age_days: Option<i64>,
    max_age_days: i64,
    model_agreement: ModelAgreement,
}

/// Assemble one use case's evidence. `covering` names the benchmarks that certify it, used only to
/// say *why* there is no evidence.
pub(crate) fn view_for(
    uc: &UseCase,
    row: Option<&UseCaseEvidenceRow>,
    covering: &[String],
    now: Timestamp,
    max_age_days: i64,
) -> EvidenceView {
    let Some(row) = row else {
        let (reason, detail) = if covering.is_empty() {
            (
                "no_benchmark",
                "no benchmark names this use case; set `use_case` on a benchmark to certify it"
                    .to_string(),
            )
        } else {
            (
                "no_finished_run",
                format!(
                    "benchmark(s) {} certify it but none has a finished run",
                    covering.join(", ")
                ),
            )
        };
        return EvidenceView {
            state: "none",
            reason: Some(reason),
            detail,
            benchmark_id: None,
            benchmark_name: None,
            run_id: None,
            status: None,
            mean_score: None,
            pass_rate: None,
            run_at: None,
            age_days: None,
            max_age_days,
            model_agreement: ModelAgreement::not_comparable("there is no evidence to compare"),
        };
    };
    let run = &row.run;
    let at = run.finished_at.unwrap_or(run.started_at);
    let stale = is_stale(at, now, max_age_days);
    let age = age_days(at, now);
    EvidenceView {
        state: if stale { "stale" } else { "fresh" },
        reason: None,
        detail: if stale {
            format!("the newest finished run is {age} days old (threshold {max_age_days}); it no longer reads as coverage")
        } else {
            format!("newest finished run is {age} days old (threshold {max_age_days})")
        },
        benchmark_id: Some(row.benchmark_id.clone()),
        benchmark_name: Some(row.benchmark_name.clone()),
        run_id: Some(run.id.clone()),
        status: Some(run.status.clone()),
        mean_score: run.mean_score,
        pass_rate: run.pass_rate,
        run_at: Some(at),
        age_days: Some(age),
        max_age_days,
        model_agreement: assess_models(&uc.expected_models, &run.report),
    }
}

/// Resolve the request's threshold: the documented default, or a positive override.
pub(crate) fn resolve_max_age(requested: Option<i64>) -> Result<i64, ApiError> {
    match requested {
        None => Ok(DEFAULT_EVIDENCE_MAX_AGE_DAYS),
        Some(d) if (1..=MAX_AGE_DAYS_CEILING).contains(&d) => Ok(d),
        Some(d) => Err(ApiError::bad_request(format!(
            "max_age_days must be between 1 and {MAX_AGE_DAYS_CEILING} (got {d}); omit it for \
             the default of {DEFAULT_EVIDENCE_MAX_AGE_DAYS}"
        ))),
    }
}

/// One evidence view per declared use case, keyed by use-case key.
pub(crate) async fn load(
    st: &AppState,
    pid: &str,
    declared: &[UseCase],
    max_age_days: i64,
) -> Result<HashMap<String, EvidenceView>, ApiError> {
    let store = st.store.clone();
    let p = pid.to_string();
    let rows = spawn_db(move || store.use_case_evidence(&p)).await?;
    let now = Timestamp::now();
    let mut out = HashMap::with_capacity(declared.len());
    for uc in declared {
        let row = rows.iter().find(|r| r.use_case == uc.key);
        let covering = if row.is_some() {
            Vec::new()
        } else {
            let store = st.store.clone();
            let (p, k) = (pid.to_string(), uc.key.clone());
            spawn_db(move || store.list_benchmarks_for_use_case(&p, &k))
                .await?
                .into_iter()
                .map(|b| b.name)
                .collect()
        };
        out.insert(
            uc.key.clone(),
            view_for(uc, row, &covering, now, max_age_days),
        );
    }
    Ok(out)
}

/// Refuse a benchmark naming a use case this project has not declared, and say what *is* declared.
///
/// Absent stays allowed (the caller does not call this). Registry-less backends answer 501 here
/// through the store's refusal rather than silently accepting an unverifiable key.
pub(crate) async fn ensure_declared(st: &AppState, pid: &str, key: &str) -> Result<(), ApiError> {
    validate_key(key).map_err(ApiError::bad_request)?;
    let store = st.store.clone();
    let p = pid.to_string();
    let declared = spawn_db(move || store.list_use_cases(&p)).await?;
    if declared.iter().any(|u| u.key == key) {
        return Ok(());
    }
    let keys: Vec<&str> = declared.iter().map(|u| u.key.as_str()).collect();
    Err(ApiError::bad_request(if keys.is_empty() {
        format!("use_case '{key}' is not declared: this project has no use cases registered yet (POST /v1/projects/{pid}/use-cases)")
    } else {
        format!(
            "use_case '{key}' is not declared in this project; declared keys: {}",
            keys.join(", ")
        )
    }))
}

/// `GET /v1/projects/{id}/use-cases/{key}/benchmarks` - which benchmarks certify a use case.
pub(crate) async fn list_covering_benchmarks(
    State(st): State<AppState>,
    headers: HeaderMap,
    Path((pid, key)): Path<(String, String)>,
) -> Result<Json<Vec<Benchmark>>, ApiError> {
    let p = authenticate(&st, &headers).await?;
    resolve_read_project(&p, Some(&pid))?;
    let store = st.store.clone();
    // A use case nobody declared is a 404, but a declared one with no benchmark is an empty list:
    // that is the "no evidence" finding, not an error.
    let (p1, k1) = (pid.clone(), key.clone());
    if spawn_db(move || store.get_use_case(&p1, &k1))
        .await?
        .is_none()
    {
        return Err(ApiError::not_found(format!("use case '{key}' not found")));
    }
    let store = st.store.clone();
    Ok(Json(
        spawn_db(move || store.list_benchmarks_for_use_case(&pid, &key)).await?,
    ))
}

#[cfg(test)]
mod tests {
    use lighttrack_core::time::Duration;
    use serde_json::json;

    use lighttrack_core::{BenchmarkRun, UseCaseKind, UseCaseStatus};

    use super::*;

    fn uc(models: &[&str]) -> UseCase {
        UseCase {
            id: "u".into(),
            project_id: "p".into(),
            key: "judge.freeform".into(),
            name: "n".into(),
            description: None,
            kind: UseCaseKind::Judge,
            status: UseCaseStatus::Active,
            component: None,
            expected_models: models.iter().map(|m| m.to_string()).collect(),
            owner: None,
            created_at: Timestamp::now(),
            updated_at: Timestamp::now(),
        }
    }

    fn row(age: i64, report: serde_json::Value) -> UseCaseEvidenceRow {
        UseCaseEvidenceRow {
            use_case: "judge.freeform".into(),
            benchmark_id: "b1".into(),
            benchmark_name: "judge corpus".into(),
            run: BenchmarkRun {
                id: "r1".into(),
                benchmark_id: "b1".into(),
                started_at: Timestamp::now() - Duration::days(age),
                finished_at: None,
                n_cases: 5,
                mean_score: Some(0.91),
                pass_rate: Some(1.0),
                cost_usd: 0.0,
                status: "passed".into(),
                p50_latency_ms: None,
                p95_latency_ms: None,
                total_tokens: None,
                report,
            },
        }
    }

    #[test]
    fn no_evidence_is_a_state_with_every_key_present() {
        let v = view_for(&uc(&["opus@xhigh"]), None, &[], Timestamp::now(), 30);
        assert_eq!((v.state, v.reason), ("none", Some("no_benchmark")));
        let j = serde_json::to_value(&v).unwrap();
        for k in [
            "benchmark_id",
            "run_id",
            "status",
            "run_at",
            "age_days",
            "reason",
        ] {
            assert!(
                j.get(k).is_some(),
                "{k} must be present (null) when there is no evidence"
            );
        }
        assert_eq!(j["model_agreement"]["state"], "not_comparable");
        let v = view_for(&uc(&[]), None, &["b".into()], Timestamp::now(), 30);
        assert_eq!(v.reason, Some("no_finished_run"));
    }

    #[test]
    fn a_run_past_the_threshold_reads_stale_not_fresh() {
        let report = json!({ "provider": "anthropic", "model": "opus", "effort": "xhigh" });
        let r = row(45, report.clone());
        let v = view_for(&uc(&["opus@xhigh"]), Some(&r), &[], Timestamp::now(), 30);
        assert_eq!(v.state, "stale");
        assert_eq!(v.age_days, Some(45));
        let v = view_for(&uc(&["opus@xhigh"]), Some(&r), &[], Timestamp::now(), 60);
        assert_eq!(v.state, "fresh", "the threshold is the caller's to move");
        assert!(matches!(v.model_agreement, ModelAgreement::Agrees { .. }));
    }

    #[test]
    fn a_disagreeing_effort_is_named_on_both_sides() {
        let r = row(
            1,
            json!({ "provider": "anthropic", "model": "opus", "effort": "low" }),
        );
        let v = view_for(&uc(&["opus@xhigh"]), Some(&r), &[], Timestamp::now(), 30);
        match v.model_agreement {
            ModelAgreement::Disagrees { expected, run, .. } => {
                assert_eq!(expected, vec!["opus@xhigh"]);
                assert_eq!(run, "anthropic/opus@low");
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn the_threshold_is_bounded() {
        assert!(matches!(
            resolve_max_age(None),
            Ok(DEFAULT_EVIDENCE_MAX_AGE_DAYS)
        ));
        assert!(matches!(resolve_max_age(Some(7)), Ok(7)));
        for bad in [0, -1, 3651] {
            assert!(resolve_max_age(Some(bad)).is_err(), "{bad}");
        }
    }
}
