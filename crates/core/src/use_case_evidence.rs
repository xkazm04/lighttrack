//! What a benchmark run says about a declared use case: does the model it measured match the one
//! the use case expects, and is the run recent enough to still count.
//!
//! Pure functions over a run's persisted `report`, so the API, the CLI and a test all read one
//! rule. Nothing here refuses anything: an unbenchmarked or disagreeing use case is a finding the
//! coverage report states, never an error.

use chrono::{DateTime, Duration, Utc};
use serde::Serialize;
use serde_json::Value;

use crate::effort::{split_effort, Effort};

/// How old a run may be before it stops reading as coverage.
///
/// A benchmark is a perishable: the model behind an alias moves, the prompt drifts, the corpus
/// ages. 30 days is a default, not a law; a request may override it (`max_age_days`).
pub const DEFAULT_EVIDENCE_MAX_AGE_DAYS: i64 = 30;

/// Whether the model a run measured is the one the use case expects.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum ModelAgreement {
    /// The run measured a declared `model[@effort]`.
    Agrees { expected: Vec<String>, run: String },
    /// The run measured something the use case did not declare. Names both sides.
    Disagrees {
        expected: Vec<String>,
        run: String,
        detail: String,
    },
    /// No honest comparison exists, and `reason` says why.
    NotComparable { reason: String },
}

impl ModelAgreement {
    pub fn not_comparable(reason: impl Into<String>) -> Self {
        ModelAgreement::NotComparable {
            reason: reason.into(),
        }
    }
}

/// Whether a run measured at `at` is older than `max_age_days` as of `now`.
pub fn is_stale(at: DateTime<Utc>, now: DateTime<Utc>, max_age_days: i64) -> bool {
    now - at > Duration::days(max_age_days)
}

/// Whole days between `at` and `now`, never negative (clock skew must not print "-1 days").
pub fn age_days(at: DateTime<Utc>, now: DateTime<Utc>) -> i64 {
    (now - at).num_days().max(0)
}

/// Compare a use case's `expected_models` (`[provider/]model[@effort]`) with the target a run
/// recorded.
///
/// The run's model is read from the report's `provider` / `model` / `effort` keys, which a
/// comparison-matrix run writes for the target it measured. A run that records none (simple mode)
/// or that measured an opaque HTTP endpoint is *not comparable* rather than assumed to agree.
///
/// Effort is part of identity: an expectation of `opus@xhigh` is not met by `opus` at the provider
/// default, because the report's `effort: null` means "the default applied", which is a different
/// thing from any named level. An expectation with no effort leaves the run's effort unconstrained.
/// Model ids are compared exactly - aliases are not resolved, so `opus` vs a dated snapshot id
/// disagrees and shows both spellings.
pub fn assess_models(expected: &[String], report: &Value) -> ModelAgreement {
    if expected.is_empty() {
        return ModelAgreement::not_comparable(
            "the use case declares no expected_models, so there is nothing to agree with",
        );
    }
    if report.get("target_kind").and_then(Value::as_str) == Some("http") {
        return ModelAgreement::not_comparable(
            "the run measured an opaque HTTP endpoint, whose model is the endpoint's own claim",
        );
    }
    let Some(model) = report
        .get("model")
        .and_then(Value::as_str)
        .filter(|m| !m.is_empty())
    else {
        return ModelAgreement::not_comparable(
            "the run's report records no target model (only comparison-matrix runs name the \
             generator they measured)",
        );
    };
    let (bare, suffix_effort) = split_effort(model);
    let effort = report
        .get("effort")
        .and_then(Value::as_str)
        .and_then(Effort::parse)
        .or(suffix_effort);
    let provider = report
        .get("provider")
        .and_then(Value::as_str)
        .filter(|p| !p.is_empty());
    let qualified = provider.map(|p| format!("{p}/{bare}"));
    let run = match (&qualified, effort) {
        (Some(q), Some(e)) => format!("{q}@{}", e.as_str()),
        (Some(q), None) => q.clone(),
        (None, Some(e)) => format!("{bare}@{}", e.as_str()),
        (None, None) => bare.to_string(),
    };

    let matches = |spec: &String| {
        let (m, want) = split_effort(spec);
        let model_ok = m == bare || qualified.as_deref() == Some(m);
        model_ok && want.is_none_or(|w| effort == Some(w))
    };
    if expected.iter().any(matches) {
        return ModelAgreement::Agrees {
            expected: expected.to_vec(),
            run,
        };
    }
    let model_named = expected.iter().any(|s| {
        let m = split_effort(s).0;
        m == bare || qualified.as_deref() == Some(m)
    });
    let detail = if model_named && effort.is_none() {
        "the model is declared but the run used the provider's default effort, which is not any \
         named level"
            .to_string()
    } else if model_named {
        "the model is declared but at a different effort".to_string()
    } else {
        "the run measured a model this use case never declared".to_string()
    };
    ModelAgreement::Disagrees {
        expected: expected.to_vec(),
        run,
        detail,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn exp(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn effort_is_part_of_identity() {
        let report = json!({ "provider": "anthropic", "model": "opus", "effort": "xhigh" });
        assert!(matches!(
            assess_models(&exp(&["opus@xhigh"]), &report),
            ModelAgreement::Agrees { .. }
        ));
        let low = json!({ "provider": "anthropic", "model": "opus", "effort": "low" });
        match assess_models(&exp(&["opus@xhigh"]), &low) {
            ModelAgreement::Disagrees { run, detail, .. } => {
                assert_eq!(run, "anthropic/opus@low");
                assert!(detail.contains("different effort"), "{detail}");
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_default_effort_run_does_not_certify_a_named_level() {
        let report = json!({ "provider": "anthropic", "model": "opus", "effort": null });
        match assess_models(&exp(&["opus@xhigh"]), &report) {
            ModelAgreement::Disagrees { detail, .. } => assert!(detail.contains("default")),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn an_expectation_without_effort_leaves_effort_open() {
        let report = json!({ "provider": "openai", "model": "gpt-5.4", "effort": "high" });
        assert!(matches!(
            assess_models(&exp(&["openai/gpt-5.4"]), &report),
            ModelAgreement::Agrees { .. }
        ));
        assert!(matches!(
            assess_models(&exp(&["gpt-5.4"]), &report),
            ModelAgreement::Agrees { .. }
        ));
    }

    #[test]
    fn the_effort_suffix_on_the_model_counts() {
        let report = json!({ "provider": "anthropic", "model": "opus@xhigh" });
        assert!(matches!(
            assess_models(&exp(&["opus@xhigh"]), &report),
            ModelAgreement::Agrees { .. }
        ));
    }

    #[test]
    fn an_undeclared_model_disagrees_and_names_both() {
        let report = json!({ "provider": "google", "model": "gemini-3" });
        match assess_models(&exp(&["opus@xhigh"]), &report) {
            ModelAgreement::Disagrees {
                expected,
                run,
                detail,
            } => {
                assert_eq!(expected, vec!["opus@xhigh"]);
                assert_eq!(run, "google/gemini-3");
                assert!(detail.contains("never declared"));
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn missing_pieces_are_not_comparable_with_a_reason() {
        for (e, r) in [
            (exp(&[]), json!({ "model": "opus" })),
            (exp(&["opus"]), json!({ "mode": "simple" })),
            (exp(&["opus"]), json!(null)),
            (
                exp(&["opus"]),
                json!({ "model": "opus", "target_kind": "http" }),
            ),
        ] {
            match assess_models(&e, &r) {
                ModelAgreement::NotComparable { reason } => assert!(!reason.is_empty()),
                other => panic!("{other:?}"),
            }
        }
    }

    #[test]
    fn staleness_is_strictly_older_than_the_threshold() {
        let now = Utc::now();
        assert!(!is_stale(now - Duration::days(30), now, 30));
        assert!(is_stale(now - Duration::days(31), now, 30));
        assert_eq!(age_days(now + Duration::days(2), now), 0);
    }
}
