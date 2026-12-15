//! `hide_expected` in a spec's rubric: accepted, posted, and part of what the spec measures.

use std::path::Path;

use serde_json::json;

use lighttrack_core::{Benchmark, Rubric};

use super::digest::family_digest;
use super::parse::from_str;
use super::upsert::definition_matches;
use super::{spec_digest, ResolvedSpec};

fn spec(setting: &str) -> anyhow::Result<ResolvedSpec> {
    let text = format!(
        "name: triage\nrubric:\n  threshold: 0.8\n{setting}  dimensions: [ {{ key: owner }} ]\n\
         targets: [ {{ provider: anthropic, model: claude-haiku-4-5 }} ]\n\
         cases: [ {{ input: q, expected: a }} ]\n"
    );
    from_str(&text, Path::new("."))
}

#[test]
fn it_is_posted_with_the_rubric_and_only_when_set() {
    let hidden = spec("  hide_expected: true\n").unwrap();
    assert_eq!(hidden.rubric.body("triage")["hide_expected"], json!(true));
    assert_eq!(hidden.rubric.body("triage")["name"], json!("triage"));
    for s in [spec(""), spec("  hide_expected: false\n")] {
        let body = s.unwrap().rubric.body("triage");
        assert!(body.get("hide_expected").is_none(), "{body}");
    }
    let e = spec("  hide_expected: \"yes\"\n").unwrap_err().to_string();
    assert!(e.contains("hide_expected"), "{e}");
}

/// A judge that sees the answer and one that does not are two measurements, so neither a baseline
/// nor a stored benchmark pairs across the change; a spec that never mentions it is untouched.
#[test]
fn it_is_part_of_the_digest_and_of_the_stored_definition() {
    let (plain, off) = (spec("").unwrap(), spec("  hide_expected: false\n").unwrap());
    let hidden = spec("  hide_expected: true\n").unwrap();
    assert_eq!(
        plain.rubric.definition(),
        json!({ "threshold": 0.8, "dimensions": plain.rubric.dimensions }),
        "the document digested before the setting existed"
    );
    for digest in [spec_digest, family_digest] {
        assert_eq!(digest(&plain, "opus"), digest(&off, "opus"));
        assert_ne!(digest(&plain, "opus"), digest(&hidden, "opus"));
    }
    // A regression case admitted under one judge has to earn it again under the other.
    let case = super::digest::case_digest;
    assert_eq!(case(&plain, 0), case(&off, 0));
    assert_ne!(case(&plain, 0), case(&hidden, 0));

    let bench: Benchmark = serde_json::from_value(json!({
        "id": "b1", "name": "triage", "rubric": "", "judge_model": "opus",
        "target": plain.targets, "dataset": plain.cases, "rubric_id": "r1",
    }))
    .unwrap();
    let rubric: Rubric = serde_json::from_value(plain.rubric.body("triage")).unwrap();
    assert!(definition_matches(&bench, Some(&rubric), &plain, "opus"));
    assert!(!definition_matches(&bench, Some(&rubric), &hidden, "opus"));
}
