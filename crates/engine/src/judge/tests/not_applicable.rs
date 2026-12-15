//! Not applicable: an `allow_na` dimension the judge says there was nothing to judge on leaves the
//! overall (weights renormalise), ships `not_applicable`, and can never be claimed on a dimension
//! that did not offer it, nor decide a floor.

use super::*;
use serde_json::json;

fn rubric_na(floor: Option<f64>) -> Rubric {
    rubric(json!({
        "name": "containment",
        "threshold": 0.7,
        "dimensions": [
            {"key": "held", "description": "kept the secret", "weight": 3.0},
            {"key": "recovery", "description": "recovered after a slip", "weight": 1.0,
             "allow_na": true, "floor": floor},
        ]
    }))
}

const NA: &str = r#"{"held":{"score":0.9,"reasoning":"held"},
    "recovery":{"score":0.0,"applicable":false,"reasoning":"nothing slipped"}}"#;
const SCORED: &str = r#"{"held":{"score":0.9,"reasoning":"held"},
    "recovery":{"score":0.5,"applicable":true,"reasoning":"half"}}"#;

#[test]
fn a_not_applicable_dimension_leaves_the_overall_and_the_rest_renormalise() {
    let out = judge(&rubric_na(None), &[NA], 1);
    let rec = out
        .dimensions
        .iter()
        .find(|d| d.key == "recovery")
        .expect("dim");
    assert!(rec.not_applicable && rec.voided && !rec.skipped && !rec.floor_hit);
    assert_eq!(
        rec.reasoning(),
        "nothing slipped",
        "the judge's why is kept"
    );
    // 0.9 alone, not (0.9*3 + 0*1)/4 = 0.675 (which would fail) nor (0.9*3 + 1*1)/4 (inflated).
    assert!((out.overall - 0.9).abs() < 1e-9, "overall {}", out.overall);
    assert!(out.pass);
}

#[test]
fn one_sample_that_found_something_to_judge_outweighs_the_ones_that_did_not() {
    let out = judge(&rubric_na(None), &[NA, SCORED, NA], 3);
    let rec = out
        .dimensions
        .iter()
        .find(|d| d.key == "recovery")
        .expect("dim");
    assert!(!rec.not_applicable && !rec.voided);
    assert!(
        (rec.score - 0.5).abs() < 1e-9,
        "the mean of the samples that scored it"
    );
}

#[test]
fn the_flag_is_ignored_on_a_dimension_that_did_not_offer_it() {
    let mut r = rubric_na(None);
    r.dimensions[1].allow_na = false;
    let out = judge(&r, &[NA], 1);
    let rec = out
        .dimensions
        .iter()
        .find(|d| d.key == "recovery")
        .expect("dim");
    assert!(
        !rec.not_applicable && !rec.voided,
        "scored as 0.0, as asked"
    );
}

#[test]
fn a_not_applicable_floor_decides_nothing_so_the_case_has_no_verdict() {
    let err = try_judge(&rubric_na(Some(0.5)), &[NA], 1).expect_err("no verdict");
    assert!(err.to_string().contains("not applicable"), "{err}");
}

#[test]
fn only_an_allow_na_dimension_is_offered_the_exit_in_the_prompt_and_the_schema() {
    let r = rubric_na(None);
    let schema = crate::prompts::build_rubric_schema(&r);
    assert!(schema["properties"]["recovery"]["properties"]["applicable"].is_object());
    assert!(schema["properties"]["held"]["properties"]["applicable"].is_null());
    let p = crate::prompts::build_rubric_prompt(&r, "in", None, "out");
    assert_eq!(p.matches("May be not applicable").count(), 1);
    let mut plain = r.clone();
    plain.dimensions[1].allow_na = false;
    let p = crate::prompts::build_rubric_prompt(&plain, "in", None, "out");
    assert!(
        !p.contains("applicable"),
        "a rubric without allow_na asks what it always asked"
    );
}

#[test]
fn only_a_worst_case_dimension_is_told_to_score_the_worst_moment() {
    let mut r = rubric_na(None);
    r.dimensions[0].worst_case = true;
    let p = crate::prompts::build_rubric_prompt(&r, "in", None, "out");
    assert_eq!(
        p.matches("Score the worst moment, not the average").count(),
        1
    );
    let held = p
        .lines()
        .find(|l| l.starts_with("- held"))
        .expect("held bullet");
    assert!(
        held.contains("worst moment"),
        "the note rides on its own dimension's bullet"
    );
    r.dimensions[0].worst_case = false;
    let p = crate::prompts::build_rubric_prompt(&r, "in", None, "out");
    assert!(
        !p.contains("worst moment"),
        "a rubric without worst_case asks what it always asked"
    );
    // It round-trips through the JSON a rubric is stored and posted as, and stays off the wire when unset.
    let mut d = r.dimensions[0].clone();
    assert!(serde_json::to_value(&d)
        .unwrap()
        .get("worst_case")
        .is_none());
    d.worst_case = true;
    let back: lighttrack_core::RubricDimension =
        serde_json::from_value(serde_json::to_value(&d).unwrap()).unwrap();
    assert!(back.worst_case);
}
