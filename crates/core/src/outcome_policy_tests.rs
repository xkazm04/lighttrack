use super::*;
use serde_json::json;

fn rule(v: serde_json::Value) -> PolicyRule {
    serde_json::from_value(v).expect("rule parses")
}

fn github_labels() -> PolicyRule {
    rule(json!({
        "signals": { "labels_applied": "reference" },
        "dimension": "triage_correct",
        "reference": [
            { "answer_ptr": "/kind", "ref_ptr": "/kind", "op": "normalized_equal" },
            { "answer_ptr": "/sig", "ref_ptr": "/sigs", "op": "member_of" }
        ]
    }))
}

/// A minimal document fills in the schema id, `latest` and a zero settle window, and round-trips.
#[test]
fn a_minimal_rule_takes_the_documented_defaults() {
    let r = github_labels();
    assert_eq!(r.schema, OUTCOME_POLICY_SCHEMA);
    assert_eq!(r.precedence, Precedence::Latest);
    assert_eq!(r.settle_secs, 0);
    assert!(r.validate().is_ok());
    assert!(r.has_reference());
    assert_eq!(r.meaning("labels_applied"), SignalMeaning::Reference);
    assert_eq!(r.meaning("thumb"), SignalMeaning::Ignore);
    let again: PolicyRule =
        serde_json::from_value(serde_json::to_value(&r).expect("ser")).expect("de");
    assert_eq!(again, r);
}

#[test]
fn a_rule_that_could_never_decide_anything_is_refused_by_name() {
    let cases = [
        (json!({ "signals": {} }), "between 1 and"),
        (
            json!({ "signals": { "thumb": "ignore" } }),
            "every signal is ignored",
        ),
        (
            json!({ "signals": { "labels_applied": "reference" } }),
            "no `reference` comparators",
        ),
        (
            json!({ "signals": { "sent": "pass" },
                    "reference": [{ "answer_ptr": "", "ref_ptr": "", "op": "member_of" }] }),
            "no signal is mapped",
        ),
        (
            json!({ "schema": "lighttrack-outcome-policy/2", "signals": { "sent": "pass" } }),
            "schema must be",
        ),
        (
            json!({ "signals": { "two words": "pass" } }),
            "one non-blank token",
        ),
        (
            json!({ "signals": { "sent": "pass" }, "dimension": " " }),
            "omitted rather than blank",
        ),
        (
            json!({ "signals": { "labels_applied": "reference" },
                    "reference": [{ "answer_ptr": "kind", "ref_ptr": "/kind", "op": "normalized_equal" }] }),
            "RFC 6901",
        ),
    ];
    for (doc, needle) in cases {
        let e = rule(doc.clone()).validate().expect_err("must refuse");
        assert!(e.contains(needle), "{doc}: {e}");
    }
}

/// An unknown meaning or operator is a parse error, not a signal that silently reads as ignored.
#[test]
fn an_unknown_meaning_or_operator_does_not_parse() {
    assert!(serde_json::from_value::<PolicyRule>(json!({ "signals": { "x": "maybe" } })).is_err());
    assert!(serde_json::from_value::<PolicyRule>(json!({
        "signals": { "x": "reference" },
        "reference": [{ "answer_ptr": "", "ref_ptr": "", "op": "regex" }]
    }))
    .is_err());
}
