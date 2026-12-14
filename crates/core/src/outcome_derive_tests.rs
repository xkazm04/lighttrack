use super::*;
use chrono::TimeZone;
use serde_json::json;

use crate::outcome::OutcomeSubject;

fn rule(v: serde_json::Value) -> PolicyRule {
    serde_json::from_value(v).expect("rule parses")
}

fn at(secs: i64) -> DateTime<Utc> {
    Utc.timestamp_opt(1_800_000_000 + secs, 0)
        .single()
        .expect("ts")
}

fn outcome(id: &str, signal: &str, value: Option<serde_json::Value>, secs: i64) -> Outcome {
    Outcome {
        id: id.into(),
        project_id: "p".into(),
        subject: OutcomeSubject::Event("e1".into()),
        signal: signal.into(),
        value,
        actor: None,
        source: "sdk".into(),
        observed_at: at(secs),
        created_at: at(secs),
    }
}

fn verdicts() -> PolicyRule {
    rule(
        json!({ "signals": { "sent": "pass", "reverted": "fail", "viewed": "ignore" }, "settle_secs": 60 }),
    )
}

fn triage() -> PolicyRule {
    rule(json!({
        "signals": { "labels_applied": "reference" },
        "dimension": "triage_correct",
        "reference": [
            { "answer_ptr": "/kind", "ref_ptr": "/kind", "op": "normalized_equal" },
            { "answer_ptr": "/sig", "ref_ptr": "/sigs", "op": "member_of" }
        ]
    }))
}

fn pass_of(d: Derivation) -> bool {
    match d {
        Derivation::Decided(d) => d.pass,
        other => panic!("expected a decision, got {other:?}"),
    }
}

/// The newest outcome the rule reads decides; an ignored or unnamed signal never does, however new.
#[test]
fn the_latest_read_outcome_decides() {
    let r = verdicts();
    let os = [
        outcome("o1", "sent", None, 0),
        outcome("o2", "reverted", None, 10),
        outcome("o3", "viewed", None, 20),
        outcome("o4", "unknown_signal", None, 30),
    ];
    assert!(!pass_of(derive(&r, None, &os, at(1000))));
    assert!(pass_of(derive(&r, None, &os[..1], at(1000))));
    // Input order is not part of the answer.
    let mut rev = os.to_vec();
    rev.reverse();
    assert_eq!(
        derive(&r, None, &rev, at(1000)),
        derive(&r, None, &os, at(1000))
    );
}

#[test]
fn an_answer_is_pending_until_its_deciding_outcome_has_settled() {
    let r = verdicts();
    let os = [outcome("o1", "sent", None, 0)];
    assert_eq!(derive(&r, None, &os, at(59)), Derivation::Pending);
    assert!(pass_of(derive(&r, None, &os, at(60))));
}

#[test]
fn outcomes_the_rule_does_not_read_are_no_signal() {
    let os = [
        outcome("o1", "viewed", None, 0),
        outcome("o2", "thumb", None, 1),
    ];
    assert_eq!(
        derive(&verdicts(), None, &os, at(1000)),
        Derivation::NoSignal
    );
    assert_eq!(
        derive(&verdicts(), None, &[], at(1000)),
        Derivation::NoSignal
    );
}

/// The Lab #1 rule: kind equal and sig a member of the maintainers' sigs.
#[test]
fn a_reference_signal_compares_the_stored_answer_with_the_reference() {
    let r = triage();
    let reference = json!({ "kind": "bug", "sigs": ["node", "scheduling"] });
    let os = [outcome("o1", "labels_applied", Some(reference.clone()), 0)];
    let right = json!("{\"kind\":\"bug\",\"sig\":\"scheduling\",\"reason\":\"x\"}");
    let wrong = json!("{\"kind\":\"bug\",\"sig\":\"network\"}");
    match derive(&r, Some(&right), &os, at(1)) {
        Derivation::Decided(d) => {
            assert!(d.pass);
            assert_eq!(d.reference, Some(reference));
            assert_eq!(d.outcome_id, "o1");
        }
        other => panic!("{other:?}"),
    }
    assert!(!pass_of(derive(&r, Some(&wrong), &os, at(1))));
    // Prose where JSON was expected is a wrong answer, not an error.
    assert!(!pass_of(derive(
        &r,
        Some(&json!("I think it is a bug")),
        &os,
        at(1)
    )));
}

/// A reference that cannot decide is counted, never guessed into a fail.
#[test]
fn an_undecidable_reference_is_unusable() {
    let r = triage();
    let answer = json!({ "kind": "bug", "sig": "node" });
    let no_value = [outcome("o1", "labels_applied", None, 0)];
    let no_sigs = [outcome(
        "o1",
        "labels_applied",
        Some(json!({ "kind": "bug" })),
        0,
    )];
    let ok = [outcome(
        "o1",
        "labels_applied",
        Some(json!({ "kind": "bug", "sigs": [] })),
        0,
    )];
    assert!(matches!(
        derive(&r, Some(&answer), &no_value, at(1)),
        Derivation::Unusable(_)
    ));
    assert!(matches!(
        derive(&r, Some(&answer), &no_sigs, at(1)),
        Derivation::Unusable(_)
    ));
    assert!(matches!(
        derive(&r, None, &ok, at(1)),
        Derivation::Unusable(_)
    ));
}

fn policy() -> OutcomePolicy {
    OutcomePolicy {
        project_id: "triage".into(),
        name: "github-labels".into(),
        version: 1,
        rule: triage(),
        created_at: at(0),
    }
}

/// The derived label is what calibration pairs on: a deterministic id, the reserved labeler, an
/// explicit pass, the policy's dimension, and the reference in `note`.
#[test]
fn a_decision_becomes_a_label_that_replays_onto_itself() {
    let d = OutcomeDecision {
        pass: false,
        reference: Some(json!({ "sigs": ["node"], "kind": "bug" })),
        signal: "labels_applied".into(),
        outcome_id: "o1".into(),
        observed_at: at(0),
    };
    let l = derived_label(&policy(), "e1", &d, at(5));
    assert_eq!(l.id, derived_label_id("triage", "github-labels", 1, "e1"));
    assert!(l.id.starts_with("ol-") && l.id.len() == 35);
    assert_eq!(l.labeler, "outcome:github-labels@v1");
    assert_eq!(l.subject, LabelSubject::Event("e1".into()));
    assert_eq!((l.value, l.pass), (0.0, Some(false)));
    assert_eq!(l.dimensions.len(), 1);
    assert_eq!(
        (l.dimensions[0].key.as_str(), l.dimensions[0].value),
        ("triage_correct", 0.0)
    );
    assert_eq!(l.note.as_deref(), Some(r#"{"kind":"bug","sigs":["node"]}"#));
    // Same inputs, same id; any part of the key changing, another id.
    assert_eq!(derived_label(&policy(), "e1", &d, at(99)).id, l.id);
    for other in [
        derived_label_id("triage", "github-labels", 2, "e1"),
        derived_label_id("triage", "github-labels", 1, "e2"),
        derived_label_id("other", "github-labels", 1, "e1"),
        derived_label_id("triage", "thumbs", 1, "e1"),
    ] {
        assert_ne!(other, l.id);
    }
}
