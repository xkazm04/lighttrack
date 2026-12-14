//! The `add` half of a proposal, without a server: mined rows folded into entries, what each
//! entry proves, what is withheld, and what a reviewer is shown.

use std::collections::BTreeMap;

use serde_json::{json, Value};

use lighttrack_core::dataset_lineage::input_fingerprint;
use lighttrack_core::{CaseClass, OutcomePolicy};

use super::add::{assemble, EventFacts, Evidence, WITHHELD_SERVED_PASSES};
use super::propose::{build, tests::seeded, Proposal};
use super::render;
use super::signals::{Mined, Row, JUDGE_VS_OUTCOME, REGRESSION, REPLAY_LOST};

const AT: &str = "2026-12-14T00:00:00.000000000Z";

pub(crate) fn policy(dimension: Option<&str>) -> OutcomePolicy {
    serde_json::from_value(json!({
        "project_id": "lab", "name": "github-labels", "version": 1, "created_at": AT,
        "rule": {
            "schema": "lighttrack-outcome-policy/1",
            "signals": { "labels_applied": "reference" },
            "dimension": dimension,
            "reference": [
                { "answer_ptr": "/kind", "ref_ptr": "/kind", "op": "normalized_equal" },
                { "answer_ptr": "/sig", "ref_ptr": "/sigs", "op": "member_of" },
            ],
        },
    }))
    .expect("policy")
}

fn row(event: &str, signal: &'static str, reference: Option<Value>) -> Row {
    Row {
        event: event.into(),
        signal,
        policy: (signal == JUDGE_VS_OUTCOME).then(|| policy(Some("triage_correct"))),
        reference,
        replay: (signal == REPLAY_LOST).then(|| "replay-1".to_string()),
    }
}

/// Events by id: `(input, served answer)`.
fn world(events: &[(&str, &str, &str)]) -> BTreeMap<String, EventFacts> {
    events
        .iter()
        .map(|(id, input, output)| {
            (
                id.to_string(),
                EventFacts {
                    sha256: crate::spec::sha256_text(input),
                    fingerprint: input_fingerprint(input),
                    output: json!(output),
                },
            )
        })
        .collect()
}

/// What the benchmark already has: one mined case, by the event it came from.
fn known() -> std::collections::BTreeSet<String> {
    ["ev-already-a-case".to_string()].into()
}

fn fold(mined: Mined, events: &[(&str, &str, &str)]) -> (Vec<super::add::AddEntry>, Evidence) {
    let world = world(events);
    let mut fetch = |id: &str| world.get(id).cloned();
    assemble(
        mined,
        AT,
        &["outcomes", "replays", "regression"],
        &known(),
        &mut fetch,
    )
}

const WRONG: &str = r#"{"kind":"bug","sig":"network","reason":"SECRET-ANSWER"}"#;
const RIGHT: &str = r#"{"kind":"bug","sig":"node","reason":"SECRET-ANSWER"}"#;

fn reference() -> Value {
    json!({ "kind": "bug", "sigs": ["node"] })
}

#[test]
fn four_answers_to_one_input_are_one_entry_counted_both_ways() {
    let mut mined = Mined::default();
    for ev in ["e1", "e2", "e3"] {
        mined
            .rows
            .push(row(ev, JUDGE_VS_OUTCOME, Some(reference())));
    }
    mined
        .rows
        .push(row("e9", JUDGE_VS_OUTCOME, Some(reference())));
    for (ev, pass) in [
        ("e1", false),
        ("e2", false),
        ("e3", false),
        ("e4", true),
        ("e9", false),
    ] {
        mined.outcome_pass.insert(ev.into(), pass);
    }
    let events = [
        ("e1", "SECRET-INPUT one", WRONG),
        // The same input re-sent with other spacing and case: the same case.
        ("e2", "secret-input   ONE", WRONG),
        ("e3", "SECRET-INPUT one", WRONG),
        ("e4", "SECRET-INPUT one", RIGHT),
        ("e9", "SECRET-INPUT two", WRONG),
    ];
    let (add, ev) = fold(mined, &events);
    assert_eq!((ev.add.rows, ev.add.inputs), (4, 2));
    assert_eq!(ev.signals[JUDGE_VS_OUTCOME].rows, 4);
    assert_eq!(add.len(), 2);
    let one = add
        .iter()
        .find(|e| e.source.event == "e1")
        .expect("e1's entry");
    assert_eq!(one.also, ["e2", "e3"]);
    assert_eq!(one.rows, 3);
    assert_eq!(
        one.source.sha256,
        crate::spec::sha256_text("SECRET-INPUT one")
    );
    assert!(
        one.id.starts_with("mined-") && one.id.len() == 18,
        "{}",
        one.id
    );
    assert_eq!(one.expected, Some(reference()));
    assert_eq!(
        one.tier,
        Some(CaseClass::Separating),
        "e4 answered it right"
    );
    let proof = one
        .proof
        .as_ref()
        .expect("an outcome signal carries a proof");
    assert_eq!(
        (proof.served.as_str(), proof.reference.as_str()),
        ("fail", "pass")
    );
    assert_eq!(proof.served_answers, 3);
    assert_eq!(proof.policy, "github-labels@v1");
    assert_eq!(one.mined.dimension.as_deref(), Some("triage_correct"));
    let two = add
        .iter()
        .find(|e| e.source.event == "e9")
        .expect("e9's entry");
    assert_eq!(two.tier, Some(CaseClass::Hard), "nobody answered it right");

    // Ids and hashes only: neither the input nor the answer is anywhere in what gets written.
    let text = serde_json::to_string(&(add, ev)).expect("json");
    assert!(!text.to_lowercase().contains("secret"), "{text}");
}

#[test]
fn an_answer_the_reference_accepts_is_never_proposed() {
    let mut mined = Mined::default();
    // The label said fail, but the served answer matches the reference: nothing fails this case.
    mined
        .rows
        .push(row("e1", JUDGE_VS_OUTCOME, Some(reference())));
    // The judge failed an answer the outcome passed: evidence about the judge.
    mined
        .reversed
        .push(row("e2", JUDGE_VS_OUTCOME, Some(reference())));
    mined
        .reversed
        .push(row("e3", JUDGE_VS_OUTCOME, Some(reference())));
    // A reference with no member to be cannot be passed by any answer.
    mined.rows.push(row(
        "e5",
        JUDGE_VS_OUTCOME,
        Some(json!({ "kind": "bug", "sigs": [] })),
    ));
    mined
        .rows
        .push(row("gone", JUDGE_VS_OUTCOME, Some(reference())));
    // Mined before and applied: the benchmark has a case from this event already.
    mined.rows.push(row(
        "ev-already-a-case",
        JUDGE_VS_OUTCOME,
        Some(reference()),
    ));
    let events = [
        ("ev-already-a-case", "input z", WRONG),
        ("e1", "input a", RIGHT),
        ("e2", "input b", RIGHT),
        ("e3", "input b", RIGHT),
        ("e5", "input c", WRONG),
    ];
    let (add, ev) = fold(mined, &events);
    assert!(add.is_empty(), "{add:?}");
    assert_eq!(ev.skipped[WITHHELD_SERVED_PASSES], 1);
    assert_eq!(ev.skipped["reference_unsatisfiable"], 1);
    assert_eq!(ev.skipped["event_unreadable"], 1);
    assert_eq!(ev.skipped["already_in_benchmark"], 1);
    assert_eq!(
        ev.withheld.len(),
        1,
        "two answers to one input are one input"
    );
    assert_eq!(ev.withheld[0].event, "e2");
    assert_eq!(ev.withheld[0].also, ["e3"]);
}

#[test]
fn a_judge_only_signal_has_no_proof_and_a_text_like_reference_is_withheld() {
    let mut mined = Mined::default();
    mined.rows.push(row("r1", REPLAY_LOST, None));
    mined.rows.push(row("g1", REGRESSION, None));
    // Listed twice by two replays: one row.
    mined.rows.push(row("r1", REPLAY_LOST, None));
    let essay = json!({ "kind": "bug", "sigs": ["node"], "note": "x".repeat(65) });
    mined.rows.push(row("o1", JUDGE_VS_OUTCOME, Some(essay)));
    mined.outcome_pass.insert("o1".into(), false);
    let events = [
        ("r1", "input r", RIGHT),
        ("g1", "input g", RIGHT),
        ("o1", "input o", WRONG),
    ];
    let (add, ev) = fold(mined, &events);
    let signals: Vec<&str> = add.iter().map(|e| e.mined.signal.as_str()).collect();
    assert_eq!(
        signals,
        [JUDGE_VS_OUTCOME, REPLAY_LOST, REGRESSION],
        "proofs first"
    );
    assert!(add[0].proof.is_some());
    assert_eq!(add[0].expected, None, "too long to be a label");
    assert_eq!(add[0].expected_sha256.as_ref().map(String::len), Some(64));
    assert_eq!(ev.skipped["expected_withheld"], 1);
    for e in &add[1..] {
        assert_eq!(e.proof, None);
        assert_eq!(e.tier, None, "no outcome label says what it measures");
    }
    assert_eq!(add[1].mined.replay.as_deref(), Some("replay-1"));
    assert_eq!(add[1].rows, 1);
    let raw = serde_json::to_value(&add[1]).expect("json");
    assert_eq!(raw["proof"], Value::Null, "present and null, not absent");
    assert_eq!(raw["expected"], Value::Null);
}

pub(crate) fn proposal_with_add() -> Proposal {
    let mut mined = Mined::default();
    mined
        .rows
        .push(row("e1", JUDGE_VS_OUTCOME, Some(reference())));
    mined.rows.push(row("r1", REPLAY_LOST, None));
    mined
        .reversed
        .push(row("e2", JUDGE_VS_OUTCOME, Some(reference())));
    mined.outcome_pass.insert("e1".into(), false);
    let events = [
        ("e1", "SECRET-INPUT a", WRONG),
        ("e2", "SECRET-INPUT b", RIGHT),
        ("r1", "SECRET-INPUT c", RIGHT),
    ];
    let (add, evidence) = fold(mined, &events);
    let mut p = build("triage", &seeded(), AT);
    p.add = add;
    p.evidence = Some(evidence);
    p
}

#[test]
fn the_file_round_trips_and_the_review_copy_shows_ids_not_text() {
    let p = proposal_with_add();
    let text = serde_json::to_string_pretty(&p).expect("json");
    assert_eq!(serde_json::from_str::<Proposal>(&text).expect("typed"), p);
    let raw: Value = serde_json::from_str(&text).expect("json");
    for key in ["id", "source", "expected", "tier", "mined", "proof"] {
        assert!(raw["add"][0].get(key).is_some(), "add[0] lacks {key}");
    }
    assert_eq!(raw["evidence"]["add"], json!({ "rows": 2, "inputs": 2 }));

    let md = render::markdown(&p);
    assert!(md.contains("## Add (2)"), "{md}");
    assert!(
        md.contains("2 mined row(s) are 2 distinct input(s)"),
        "{md}"
    );
    assert!(
        md.contains("| judge_vs_outcome | hard | `e1` | 0 | served **fail** (1)"),
        "{md}"
    );
    assert!(md.contains("none: a judge-only signal"), "{md}");
    assert!(
        md.contains("**Not proposed (1).**") && md.contains("- `e2`"),
        "{md}"
    );
    assert!(!(text + &md).contains("SECRET"));
}
