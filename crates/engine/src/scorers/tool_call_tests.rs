//! Every operator passes and fails; order any vs exact; negative cases; unparseable output.

use serde_json::json;

use super::*;
use lighttrack_core::{DimensionCheck, DimensionKind};

fn exp(v: serde_json::Value) -> ExpectedCalls {
    ExpectedCalls::parse(&v.to_string()).expect("expectation")
}

fn cand(v: serde_json::Value) -> CandidateCalls {
    CandidateCalls::parse(&v.to_string()).expect("candidate")
}

fn part(p: ToolCallPart, e: &ExpectedCalls, c: &CandidateCalls) -> f64 {
    score(p, e, c).expect("score").score
}

fn con(v: serde_json::Value) -> ArgConstraint {
    serde_json::from_value(v).expect("constraint")
}

#[test]
fn every_operator_passes_and_fails() {
    let cases = [
        (json!({ "eq": "sold" }), json!("sold"), json!("available")),
        (json!({ "eq": 3 }), json!(3.0), json!(4)),
        (
            json!({ "eq": "Sold", "ci": true }),
            json!("sOLD"),
            json!("sale"),
        ),
        (json!({ "in": ["a", "b"] }), json!("b"), json!("c")),
        (
            json!({ "regex": "^pet-\\d+$" }),
            json!("pet-42"),
            json!("dog-42"),
        ),
        (
            json!({ "range": { "min": 1, "max": 50 } }),
            json!(20),
            json!(51),
        ),
        (json!({ "range": { "min": 1 } }), json!("7"), json!(0)),
        (
            json!({ "contains": "fluffy" }),
            json!("a fluffy cat"),
            json!("a cat"),
        ),
        (
            json!({ "contains": "FLUFFY", "ci": true }),
            json!("fluffy"),
            json!("bald"),
        ),
        (
            json!({ "present": true }),
            json!(0),
            serde_json::Value::Null,
        ),
    ];
    for (c, good, bad) in cases {
        let k = con(c.clone());
        assert!(
            satisfied(&k, Some(&good)).unwrap(),
            "{c} should accept {good}"
        );
        assert!(
            !satisfied(&k, Some(&bad)).unwrap(),
            "{c} should refuse {bad}"
        );
        assert!(
            !satisfied(&k, None).unwrap(),
            "{c}: an absent argument satisfies nothing but `any`"
        );
    }
    let any = con(json!({ "any": true }));
    assert!(satisfied(&any, None).unwrap() && satisfied(&any, Some(&json!(1))).unwrap());
    assert!(satisfied(&con(json!({ "regex": "(" })), Some(&json!("x"))).is_err());
}

#[test]
fn the_three_parts_score_a_right_a_wrong_and_an_extra_call() {
    let e = exp(json!({ "calls": [{ "name": "pets_find", "args": {
        "status": { "eq": "available" }, "limit": { "range": { "max": 50 } } } }] }));
    let right = cand(json!({ "tool_calls": [{ "name": "pets_find",
        "arguments": { "status": "available", "limit": 10 } }] }));
    assert_eq!(part(ToolCallPart::Name, &e, &right), 1.0);
    assert_eq!(part(ToolCallPart::Args, &e, &right), 1.0);
    assert_eq!(part(ToolCallPart::Extra, &e, &right), 1.0);

    let half = cand(json!({ "tool_calls": [{ "name": "pets_find",
        "arguments": { "status": "sold", "limit": 10 } }] }));
    assert_eq!(part(ToolCallPart::Args, &e, &half), 0.5);

    let wrong_tool = cand(json!({ "tool_calls": [{ "name": "pets_list",
        "arguments": { "status": "available", "limit": 10 } }] }));
    assert_eq!(part(ToolCallPart::Name, &e, &wrong_tool), 0.0);
    assert_eq!(
        part(ToolCallPart::Args, &e, &wrong_tool),
        0.0,
        "no argument credit on the wrong tool"
    );

    let extra = cand(json!({ "tool_calls": [
        { "name": "pets_find", "arguments": { "status": "available", "limit": 10 } },
        { "name": "pets_get", "arguments": { "pet_id": "1" } }] }));
    assert_eq!(part(ToolCallPart::Name, &e, &extra), 1.0);
    assert_eq!(part(ToolCallPart::Extra, &e, &extra), 0.0);
    let allow = exp(json!({ "calls": [{ "name": "pets_find" }], "extra": "allow" }));
    assert_eq!(part(ToolCallPart::Extra, &allow, &extra), 1.0);
}

#[test]
fn order_any_accepts_either_order_and_exact_does_not() {
    let calls = json!([{ "name": "a" }, { "name": "b" }]);
    let reversed = cand(json!({ "tool_calls": [{ "name": "b" }, { "name": "a" }] }));
    let any = exp(json!({ "calls": calls.clone() }));
    let exact = exp(json!({ "calls": calls, "order": "exact" }));
    assert_eq!(part(ToolCallPart::Name, &any, &reversed), 1.0);
    assert_eq!(part(ToolCallPart::Name, &exact, &reversed), 0.0);
    let in_order = cand(json!({ "tool_calls": [{ "name": "a" }, { "name": "b" }] }));
    assert_eq!(part(ToolCallPart::Name, &exact, &in_order), 1.0);
}

#[test]
fn a_duplicate_tool_matches_the_call_that_satisfies_its_constraints() {
    let e = exp(
        json!({ "calls": [{ "name": "get", "args": { "id": { "eq": "2" } } }],
                        "extra": "allow" }),
    );
    let c = cand(json!({ "tool_calls": [
        { "name": "get", "arguments": { "id": "1" } },
        { "name": "get", "arguments": { "id": "2" } }] }));
    assert_eq!(part(ToolCallPart::Args, &e, &c), 1.0);
}

#[test]
fn a_negative_case_passes_only_when_nothing_is_called() {
    let e = exp(json!({ "calls": [] }));
    let quiet = cand(json!({ "tool_calls": [], "content": "I can't help with that." }));
    let spurious = cand(json!({ "tool_calls": [{ "name": "pets_find" }] }));
    assert_eq!(part(ToolCallPart::Name, &e, &quiet), 1.0);
    assert_eq!(part(ToolCallPart::Name, &e, &spurious), 0.0);
    assert_eq!(part(ToolCallPart::Extra, &e, &spurious), 0.0);
}

fn dim(p: Option<ToolCallPart>) -> RubricDimension {
    RubricDimension {
        key: "k".into(),
        description: "d".into(),
        weight: 1.0,
        anchors: vec![],
        floor: None,
        kind: DimensionKind::ToolCall,
        check: DimensionCheck {
            part: p,
            ..DimensionCheck::default()
        },
        allow_na: false,
        worst_case: false,
    }
}

#[test]
fn unparseable_output_scores_zero_with_a_reason_and_operator_errors_are_errors() {
    let e = json!({ "calls": [{ "name": "a" }] }).to_string();
    for p in [ToolCallPart::Name, ToolCallPart::Args, ToolCallPart::Extra] {
        let (s, why) = evaluate(&dim(Some(p)), Some(&e), "I would call a").unwrap();
        assert_eq!(s, Some(0.0));
        assert!(why.contains("not a rendered tool-call answer"), "{why}");
    }
    assert!(evaluate(&dim(None), Some(&e), "{}").is_err(), "no part");
    assert!(
        evaluate(&dim(Some(ToolCallPart::Name)), None, "{}").is_err(),
        "no expected"
    );
    assert!(
        evaluate(&dim(Some(ToolCallPart::Name)), Some("prose"), "{}").is_err(),
        "a prose expectation is the operator's error"
    );
}
