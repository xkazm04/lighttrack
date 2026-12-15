use super::*;
use crate::replay_traffic::candidate_arm::Generated;
use lighttrack_core::time::{Duration, Timestamp};
use serde_json::json;

fn policy(signals: Value) -> OutcomePolicy {
    serde_json::from_value(json!({
        "project_id": "p", "name": "labels", "version": 2,
        "rule": {
            "schema": "lighttrack-outcome-policy/1", "signals": signals, "settle_secs": 60,
            "reference": [{ "answer_ptr": "/kind", "ref_ptr": "/kind", "op": "normalized_equal" }],
        },
    }))
    .expect("a policy")
}

fn ev(id: &str, served: &str) -> Replayable {
    Replayable {
        event_id: id.into(),
        trace_id: None,
        ts: Timestamp::now(),
        system: None,
        user: "q".into(),
        served_output: served.into(),
        served_target: "claude/opus".into(),
        scrubbed: false,
    }
}

fn answered(text: &str) -> std::result::Result<Generated, String> {
    Ok(Generated {
        answer: text.into(),
        cost_usd: 0.0,
        latency_ms: None,
        tokens: 0,
    })
}

fn outcome(signal: &str, value: Option<Value>, age_secs: i64) -> Outcome {
    serde_json::from_value(json!({
        "id": format!("o-{signal}"), "project_id": "p", "subject": "event:e1",
        "signal": signal, "value": value,
        "observed_at": Timestamp::now() - Duration::seconds(age_secs),
    }))
    .expect("an outcome")
}

fn anchor(p: &OutcomePolicy, served: &str, o: &[Outcome]) -> Derivation {
    derive(
        &p.rule,
        Some(&Value::String(served.into())),
        o,
        Timestamp::now(),
    )
}

/// Both arms are held against the same reference by the same comparator: the served answer by
/// the derivation, the candidate's by `score_against_reference`.
#[test]
fn both_arms_are_compared_with_the_reference_the_outcome_recorded() {
    let p = policy(json!({ "labels_applied": "reference" }));
    let served = r#"{"kind":"bug"}"#;
    let o = [outcome(
        "labels_applied",
        Some(json!({ "kind": "Bug" })),
        3600,
    )];
    let anchors = vec![anchor(&p, served, &o); 3];
    assert_eq!(covered(&anchors), 3);
    let sampled = vec![ev("e1", served), ev("e2", served), ev("e3", served)];
    let candidates = vec![
        answered(r#"{"kind":"feature"}"#),
        answered("```json\n{\"kind\": \"BUG\"}\n```"),
        answered(served),
    ];
    let cohort = Cohort {
        sampled: &sampled,
        candidates: &candidates,
    };
    let scores = by_outcome(&p, &cohort, &anchors);
    let read = |s: &CaseScores| {
        let c = s.candidate.as_ref().expect("a candidate verdict");
        (
            s.served.as_ref().unwrap().verdict.pass,
            c.verdict.pass,
            c.source.clone(),
        )
    };
    assert_eq!(read(&scores[0]), (true, false, Source::Reference));
    // A fenced, differently-cased answer is the same answer under the comparator.
    assert_eq!(read(&scores[1]), (true, true, Source::Reference));
    assert_eq!(read(&scores[2]), (true, true, Source::Identical));
    assert_eq!(
        scores[0].served.as_ref().unwrap().source,
        Source::Outcome("o-labels_applied".into())
    );
    assert_eq!(scores[0].candidate.as_ref().unwrap().verdict.score, 0.0);
    assert!(scores.iter().all(|s| s.errors.is_empty()));
}

/// A thumbs-up is about the answer it was given for. It scores the served arm; the candidate has
/// a verdict only when it said the very same thing.
#[test]
fn an_outcome_without_a_reference_does_not_score_a_different_answer() {
    let p = policy(json!({ "thumb_up": "pass", "labels_applied": "reference" }));
    let o = [outcome("thumb_up", None, 3600)];
    let anchors = vec![anchor(&p, "fine", &o); 2];
    // Settled, but not something a candidate can be held against.
    assert_eq!(covered(&anchors), 0);
    let sampled = vec![ev("e1", "fine"), ev("e2", "fine")];
    let candidates = vec![answered("something else"), answered("fine")];
    let cohort = Cohort {
        sampled: &sampled,
        candidates: &candidates,
    };
    let scores = by_outcome(&p, &cohort, &anchors);
    assert!(scores[0].served.as_ref().is_some_and(|s| s.verdict.pass));
    assert!(scores[0].candidate.is_none());
    assert!(scores[0].errors[0].contains("does not score a different one"));
    assert_eq!(
        scores[1].candidate.as_ref().unwrap().source,
        Source::Identical
    );
}

/// Pending, unread and unusable outcomes are no verdict for either arm — void, never a fail.
#[test]
fn an_answer_the_policy_cannot_settle_has_no_verdict() {
    let p = policy(json!({ "labels_applied": "reference" }));
    let served = r#"{"kind":"bug"}"#;
    let settled = |age| outcome("labels_applied", Some(json!({ "kind": "bug" })), age);
    let anchors = vec![
        anchor(&p, served, &[settled(5)]),
        anchor(&p, served, &[outcome("viewed", None, 3600)]),
        anchor(&p, served, &[outcome("labels_applied", None, 3600)]),
        anchor(&p, served, &[]),
    ];
    assert_eq!(covered(&anchors), 0);
    let sampled: Vec<Replayable> = (0..4).map(|i| ev(&format!("e{i}"), served)).collect();
    let candidates: Vec<_> = (0..4).map(|_| answered(served)).collect();
    let cohort = Cohort {
        sampled: &sampled,
        candidates: &candidates,
    };
    let scores = by_outcome(&p, &cohort, &anchors);
    assert!(scores
        .iter()
        .all(|s| s.served.is_none() && s.candidate.is_none()));
    assert!(scores[0].errors[0].contains("settle window"));
    assert!(scores[1].errors[0].contains("no outcome the policy reads"));
    assert!(scores[2].errors[0].contains("no value"));
    // A candidate that could not answer is void on its side only.
    let failed = vec![Err::<Generated, String>("boom".into())];
    let ok = vec![anchor(&p, served, &[settled(3600)])];
    let one = by_outcome(
        &p,
        &Cohort {
            sampled: &sampled[..1],
            candidates: &failed,
        },
        &ok,
    );
    assert!(one[0].served.is_some() && one[0].candidate.is_none());
}
