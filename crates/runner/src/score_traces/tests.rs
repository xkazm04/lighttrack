use super::window::fnv1a;
use super::*;
use serde_json::json;

#[test]
fn already_scored_traces_are_never_rejudged() {
    // Regardless of sampling/errors, an already-scored trace is skipped → repeated runs never
    // double-score.
    assert!(!should_score("t", false, 1, false, true));
    assert!(!should_score("t", true, 1, true, true));
}

#[test]
fn errors_always_judges_every_error_trace() {
    // An error trace that wouldn't be in the hash sample is still judged with --errors-always...
    let big_n = 1_000_000;
    assert!(should_score("some-error-trace", true, big_n, true, false));
    // ...but a success trace outside the sample is not.
    let outside = (0..)
        .map(|i| format!("s-{i}"))
        .find(|id| !fnv1a(id).is_multiple_of(big_n as u64))
        .unwrap();
    assert!(!should_score(&outside, false, big_n, true, false));
    // And without --errors-always, an out-of-sample error trace is not judged either.
    let err_outside = (0..)
        .map(|i| format!("e-{i}"))
        .find(|id| !fnv1a(id).is_multiple_of(big_n as u64))
        .unwrap();
    assert!(!should_score(&err_outside, true, big_n, false, false));
}

#[test]
fn sample_every_one_scores_all_and_is_a_stable_fraction() {
    // sample_every <= 1 → every (unscored) trace.
    for i in 0..50 {
        assert!(should_score(&format!("t-{i}"), false, 1, false, false));
        assert!(should_score(&format!("t-{i}"), false, 0, false, false));
    }
    // A coarse 1/4 sample keeps a strict subset — not none, not all — and is deterministic.
    let ids: Vec<String> = (0..400).map(|i| format!("trace-{i}")).collect();
    let picked = ids
        .iter()
        .filter(|id| should_score(id, false, 4, false, false))
        .count();
    assert!(
        picked > 0 && picked < ids.len(),
        "1/4 sample picked {picked}/400"
    );
    // Same input → same decision (stable across "cycles").
    assert_eq!(
        should_score("trace-7", false, 4, false, false),
        should_score("trace-7", false, 4, false, false)
    );
}

#[test]
fn already_scored_matches_rubric_and_root_anchor() {
    let detail = json!({
        "scores": [
            { "rubric": "helpfulness", "event_id": "root-1" },
            { "rubric": "other",       "event_id": "root-1" },
            { "rubric": "helpfulness", "event_id": "child-9" }
        ]
    });
    // Whole-trace score for this rubric, anchored to the root → already scored.
    assert!(trace_already_scored(&detail, "helpfulness", None, "root-1"));
    // A per-call score with the same rubric on a *child* span does not count as whole-trace.
    assert!(!trace_already_scored(
        &detail,
        "faithfulness",
        None,
        "root-1"
    ));
    assert!(!trace_already_scored(
        &json!({}),
        "helpfulness",
        None,
        "root-1"
    ));
}

#[test]
fn a_new_version_of_a_rubric_is_not_covered_by_the_old_versions_verdict() {
    let detail = json!({ "scores": [
        { "rubric": "integrity", "rubric_id": "v1-id", "event_id": "root-1" }
    ]});
    // Same name, new id (POST /v1/rubrics/:id/versions): the old verdict does not cover.
    assert!(!trace_already_scored(
        &detail,
        "integrity",
        Some("v2-id"),
        "root-1"
    ));
    // The same version does.
    assert!(trace_already_scored(
        &detail,
        "integrity",
        Some("v1-id"),
        "root-1"
    ));
    // A verdict that cites no id (written before verdicts carried one) still covers by name.
    let legacy = json!({ "scores": [{ "rubric": "integrity", "event_id": "root-1" }] });
    assert!(trace_already_scored(
        &legacy,
        "integrity",
        Some("v2-id"),
        "root-1"
    ));
}

#[test]
fn only_a_changed_exchange_reopens_a_scored_trace() {
    let with_stale = |stale: Value| json!({ "scores": [{ "rubric": "helpfulness", "event_id": "root-1", "stale": stale }] });
    // The judged root exchange itself moved → the verdict no longer covers, so re-score.
    assert!(!trace_already_scored(
        &with_stale(json!({ "reason": "changed", "scored_spans": 1, "current_spans": 4 })),
        "helpfulness",
        None,
        "root-1"
    ));
    // Extra spans with the same root exchange: stale to a reader, but re-judging would re-send
    // identical text. Never spend on it.
    assert!(trace_already_scored(
        &with_stale(json!({ "reason": "grown", "scored_spans": 3, "current_spans": 9 })),
        "helpfulness",
        None,
        "root-1"
    ));
    // A verdict the API reported nothing about (no coverage recorded, or an older API) keeps the
    // pre-existing skip — we never re-spend on a guess.
    assert!(trace_already_scored(
        &json!({ "scores": [{ "rubric": "helpfulness", "event_id": "root-1" }] }),
        "helpfulness",
        None,
        "root-1"
    ));
    // A corrected trace carries both verdicts; the fresh one covers, so it is not re-scored again.
    let corrected = json!({ "scores": [
        { "rubric": "helpfulness", "event_id": "root-1",
          "stale": { "reason": "changed", "scored_spans": 1, "current_spans": 4 } },
        { "rubric": "helpfulness", "event_id": "root-1" }
    ]});
    assert!(trace_already_scored(
        &corrected,
        "helpfulness",
        None,
        "root-1"
    ));
}

#[test]
fn text_field_treats_null_and_missing_as_absent() {
    let ev = json!({ "input": "hi", "output": null });
    assert_eq!(text_field(&ev, "input").as_deref(), Some("hi"));
    assert_eq!(text_field(&ev, "output"), None);
    assert_eq!(text_field(&ev, "missing"), None);
    // Non-string content is rendered as compact JSON.
    assert_eq!(
        text_field(&json!({ "input": { "q": 1 } }), "input").as_deref(),
        Some(r#"{"q":1}"#)
    );
}
