//! `--from-run` over answers given directly: which are broken, which are left out and why.

use serde_json::{json, Value};

use lighttrack_core::{BenchmarkRun, Score};

use super::from_run::{RealAnswer, RealRuns};
use super::real::{Real, CASE_GONE, FAILS_NOW, NOT_PASSED, NOT_STORED, TRUNCATED};
use super::tests::load;
use super::{block, check_with, exit_code, kill_table, Outcome};

const SPEC: &str = r#"
name: s
rubric:
  threshold: 1.0
  dimensions:
    - { key: n, kind: tool_call, weight: 2, floor: 1, check: { part: name } }
    - { key: a, kind: tool_call, check: { part: args } }
    - { key: e, kind: tool_call, check: { part: extra } }
cases_file: cases.jsonl
targets: [{ provider: openai, model: m }]
"#;

fn answer(case: usize, calls: Value) -> RealAnswer {
    let text = json!({ "tool_calls": calls, "content": "Looking." }).to_string();
    RealAnswer { case, text }
}

fn check(tag: &str, spec: &str, cases: &[Value], answers: Vec<RealAnswer>) -> Outcome {
    let lines: Vec<String> = cases.iter().map(Value::to_string).collect();
    let runs = RealRuns {
        ids: vec!["run-1".into()],
        answers,
        ..RealRuns::default()
    };
    check_with(&load(tag, spec, &lines.join("\n")), Some(runs)).unwrap()
}

fn real(o: &Outcome) -> &Real {
    o.real.as_ref().expect("a from-run tally")
}

fn tally(r: &Real, op: &str) -> (usize, usize) {
    let (_, t) = r.by_operator.iter().find(|(k, _)| *k == op).unwrap();
    (t.n, t.killed)
}

fn find(args: Value) -> Value {
    json!({ "id": "find", "input": "x",
            "expected": { "calls": [{ "name": "find_pets", "args": args }] } })
}

#[test]
fn a_real_answer_is_broken_and_its_unlisted_argument_is_named_but_does_not_fail() {
    let cases = [find(json!({ "status": { "in": ["sold", "pending"] } }))];
    let sent = json!([{ "name": "find_pets", "arguments": { "status": "pending", "limit": 20 } }]);
    let o = check("real-unlisted", SPEC, &cases, vec![answer(0, sent)]);
    let r = real(&o);
    assert_eq!(r.answers, 1);
    assert_eq!(tally(r, "arg_perturb"), (1, 1));
    assert_eq!(tally(r, "arg_drop"), (1, 1));
    assert_eq!(tally(r, "no_call"), (1, 1));
    assert_eq!(r.unchecked.keys().collect::<Vec<_>>(), ["find_pets.limit"]);
    assert!(
        o.blind().is_empty(),
        "an unlisted argument is reported, not a failure"
    );
    assert_eq!(exit_code(&o), 0);
    let table = kill_table(&o);
    assert!(
        table.contains("from run run-1: 1 passing answer(s) broken"),
        "{table}"
    );
    assert!(
        table.contains("unchecked find_pets.limit: sent in find"),
        "{table}"
    );
    let b = block(&o);
    assert_eq!(
        b["from_run"]["unchecked"][0]["cases"],
        json!(["find"]),
        "{b}"
    );
}

/// The synthesised tally is at 1.0 for `tool_swap`; the real one alone decides it is blind.
#[test]
fn a_real_survivor_makes_an_operator_blind_whatever_the_synthesised_tally_says() {
    let spec = SPEC.replace("threshold: 1.0", "threshold: 0.5");
    // The regex is loose enough to match the perturbed value too; only the real answer shows it,
    // because the case's own `example` breaks the regex and the args part is below its threshold.
    let cases = [find(
        json!({ "tag": { "regex": "^[a-z-]+$", "example": "UP" } }),
    )];
    let sent = json!([{ "name": "find_pets", "arguments": { "tag": "rex" } }]);
    let o = check("real-blind", &spec, &cases, vec![answer(0, sent)]);
    let synthesised = o.by_operator.iter().find(|(k, _)| *k == "arg_perturb");
    assert_eq!(
        synthesised.map(|(_, t)| t.n),
        Some(0),
        "its example never satisfied the regex"
    );
    assert_eq!(tally(real(&o), "arg_perturb"), (1, 0));
    assert_eq!(o.blind(), ["arg_perturb"]);
    assert_eq!(exit_code(&o), 4);
}

#[test]
fn a_real_passing_answer_proves_an_unsynthesizable_case_satisfiable() {
    let cases = [find(json!({ "order": { "regex": "^ord-\\d+$" } }))];
    let none = check("real-unsat", SPEC, &cases, vec![]);
    assert_eq!(none.unsynthesizable.len(), 1);
    assert_eq!(exit_code(&none), 1);
    let sent = json!([{ "name": "find_pets", "arguments": { "order": "ord-551" } }]);
    let o = check("real-sat", SPEC, &cases, vec![answer(0, sent)]);
    assert!(o.unsynthesizable.is_empty(), "{:?}", o.unsynthesizable);
    assert_eq!(tally(real(&o), "arg_perturb"), (1, 1));
    assert_eq!(exit_code(&o), 0);
}

#[test]
fn only_the_calls_the_case_checks_are_broken() {
    let case = json!({ "id": "c", "input": "x", "expected": { "extra": "allow",
        "calls": [{ "name": "find_pets", "args": { "status": { "eq": "sold" } } }] } });
    // Two lookups, one of them the right one: breaking the other changes nothing the case checks.
    let sent = json!([
        { "name": "get_store", "arguments": { "id": 1 } },
        { "name": "find_pets", "arguments": { "status": "sold", "limit": 5 } },
    ]);
    let o = check("real-extra", SPEC, &[case], vec![answer(0, sent)]);
    let r = real(&o);
    assert!(o.blind().is_empty(), "{:?}", r.by_operator);
    assert_eq!(r.unchecked.keys().collect::<Vec<_>>(), ["find_pets.limit"]);
}

#[test]
fn an_answer_that_fails_now_or_repeats_the_synthesised_one_is_counted_not_broken() {
    let cases = [find(json!({ "status": { "eq": "sold" } }))];
    let call = |v: &str| json!([{ "name": "find_pets", "arguments": { "status": v } }]);
    let o = check(
        "real-same",
        SPEC,
        &cases,
        vec![answer(0, call("available")), answer(0, call("sold"))],
    );
    let r = real(&o);
    assert_eq!((r.answers, r.duplicates), (0, 1));
    assert_eq!(r.skipped.get(FAILS_NOW), Some(&1));
    assert_eq!(
        exit_code(&o),
        0,
        "the same answer is evidence, just not new"
    );
    // Nothing usable at all: the question `--from-run` asks was not answered.
    let o = check(
        "real-none",
        SPEC,
        &cases,
        vec![answer(0, call("available"))],
    );
    assert_eq!(exit_code(&o), 4);
    assert!(kill_table(&o).contains("proved nothing"));
}

#[test]
fn a_json_answer_is_broken_where_the_case_looks_and_its_other_fields_are_unchecked() {
    let spec = r#"
name: j
rubric:
  dimensions: [{ key: label, kind: exact, check: { path: "/label", expect: spam } }]
cases_file: cases.jsonl
targets: [{ provider: openai, model: m }]
"#;
    let cases = [json!({ "id": "a", "input": "x", "expected": { "label": "spam" } })];
    let a = RealAnswer {
        case: 0,
        text: r#"{"label":"spam","why":"links"}"#.into(),
    };
    let o = check("real-json", spec, &cases, vec![a]);
    let r = real(&o);
    assert_eq!(tally(r, "json/label_swap"), (1, 1));
    assert_eq!(tally(r, "json/field_drop"), (1, 1));
    assert_eq!(r.unchecked.keys().collect::<Vec<_>>(), ["/why"]);
}

fn score(case: u32, pass: bool, candidate: Option<Value>) -> Score {
    serde_json::from_value(json!({
        "project_id": "p", "rubric": "s:m#case", "value": 1.0, "pass": pass, "run_id": "run-1",
        "case_index": case, "scored_by": "none",
        "detail": candidate.map(|c| json!({ "candidate": c })),
    }))
    .unwrap()
}

#[test]
fn results_are_matched_by_case_id_and_the_rest_are_counted_by_reason() {
    let cases = ["kept", "new"].map(|id| json!({ "id": id, "input": "x", "expected": "y" }));
    let lines: Vec<String> = cases.iter().map(Value::to_string).collect();
    let spec = load("real-collect", SPEC, &lines.join("\n"));
    // The run's list was [gone, kept, other]: `kept` has moved from position 2 to position 1.
    let run: BenchmarkRun = serde_json::from_value(json!({
        "id": "run-1", "benchmark_id": "b", "started_at": "2026-12-15T00:00:00Z",
        "report": { "cases": [{ "case": 1, "id": "gone" }, { "case": 2, "id": "kept" }] },
    }))
    .unwrap();
    let text = |t: &str| Some(json!({ "text": t }));
    let mut got = RealRuns::default();
    got.collect(
        &spec,
        &run,
        &[
            score(1, true, text("a")),
            score(2, true, text("b")),
            score(2, false, text("c")),
            score(2, true, None),
            score(2, true, Some(json!({ "text": "d", "truncated": true }))),
            score(3, true, text("e")),
        ],
    );
    let want = RealAnswer {
        case: 0,
        text: "b".into(),
    };
    assert_eq!(got.answers, [want]);
    let n = |why: &str| got.skipped.get(why).copied();
    assert_eq!(
        n(CASE_GONE),
        Some(2),
        "one removed, one past the end of the list"
    );
    assert_eq!(
        (n(NOT_PASSED), n(NOT_STORED), n(TRUNCATED)),
        (Some(1), Some(1), Some(1))
    );
}
