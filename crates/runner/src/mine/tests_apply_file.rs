//! `spec apply` in each of the three places a spec keeps its cases: what is rewritten, and what
//! is left byte for byte as it was.

use serde_json::{json, Value};

use super::apply::plan;
use super::apply_file::{open, render, replace_block};
use super::tests_api::scratch;
use super::tests_apply::{proposal, write_spec};

const INLINE_SPEC: &str = "# Header comment.\nname: triage\ncases:\n  # the first one\n  - input: a\n    expected: \"1\"\n  - { input: b, expected: \"2\" }\n  - input: c\n    expected: \"3\"\n\n# Targets come last.\ntargets:\n  - label: echo\n    http: http://127.0.0.1:1/t\nrubric:\n  dimensions: [ { key: m, kind: exact } ]\n";

#[test]
fn an_inline_spec_keeps_everything_outside_its_cases_block() {
    let dir = scratch("inline");
    let spec = write_spec(&dir, INLINE_SPEC);
    let home = open(&spec).expect("open");
    assert_eq!(home.cases.len(), 3);
    let (path, text, cases) =
        render(&home, &plan(&home.cases, &proposal(3), None)).expect("render");
    assert_eq!(path.to_string_lossy(), spec);
    assert_eq!(cases.len(), 4, "3 - 1 retired + 2 added");
    assert!(
        text.starts_with("# Header comment.\nname: triage\ncases:\n"),
        "{text}"
    );
    assert!(
        text.contains("\n\n# Targets come last.\ntargets:\n  - label: echo\n"),
        "{text}"
    );
    assert!(
        text.ends_with("rubric:\n  dimensions: [ { key: m, kind: exact } ]\n"),
        "{text}"
    );
    let doc = crate::spec::load({
        std::fs::write(&path, &text).expect("write");
        &spec
    })
    .expect("the edited spec loads");
    let inputs: Vec<&str> = doc.cases.iter().map(|c| c.input.as_str()).collect();
    assert_eq!(
        inputs,
        ["a", "b", "", ""],
        "case 3 retired; two event-sourced cases appended"
    );
    assert_eq!(doc.cases[2].id.as_deref(), Some("mined-aaaaaaaaaaaa"));
    assert_eq!(
        doc.cases[2].expected.as_deref(),
        Some(r#"{"kind":"bug","sigs":["node"]}"#)
    );
    assert_eq!(doc.sources.len(), 2);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a_cases_file_is_rewritten_in_its_own_form() {
    let dir = scratch("files");
    let head = "name: triage\ntargets:\n  - { label: echo, http: \"http://127.0.0.1:1/t\" }\nrubric:\n  dimensions: [ { key: m, kind: exact } ]\n";
    // JSONL: a surviving line is the same bytes, spacing and key order included.
    let jsonl = "{\"input\":  \"a\", \"expected\": \"1\"}\n\n{\"expected\": \"2\", \"input\": \"b\"}\n{\"input\": \"c\"}\n";
    std::fs::write(dir.join("cases.jsonl"), jsonl).expect("cases");
    let spec = write_spec(&dir, &format!("{head}cases_file: cases.jsonl\n"));
    let home = open(&spec).expect("open");
    let (path, text, cases) =
        render(&home, &plan(&home.cases, &proposal(3), None)).expect("render");
    assert!(path.ends_with("cases.jsonl"));
    assert_eq!(cases.len(), 4);
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 4);
    assert_eq!(lines[0], "{\"input\":  \"a\", \"expected\": \"1\"}");
    assert_eq!(lines[1], "{\"expected\": \"2\", \"input\": \"b\"}");
    assert!(
        lines[2].contains("\"id\":\"mined-aaaaaaaaaaaa\""),
        "{}",
        lines[2]
    );

    std::fs::write(
        dir.join("cases.json"),
        "[{\"input\":\"a\"},{\"input\":\"b\"},{\"input\":\"c\"}]",
    )
    .expect("cases");
    let spec = write_spec(&dir, &format!("{head}cases_file: cases.json\n"));
    let home = open(&spec).expect("open");
    let (path, text, _) = render(&home, &plan(&home.cases, &proposal(3), None)).expect("render");
    assert!(path.ends_with("cases.json"));
    let back: Vec<Value> = serde_json::from_str(&text).expect("a JSON array");
    assert_eq!(back.len(), 4);
    assert_eq!(back[1], json!({ "input": "b" }));
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn the_cases_block_is_found_whatever_follows_it() {
    let last = "name: x\ncases:\n- input: a\n- input: b\n";
    assert_eq!(
        replace_block(last, "cases", "cases:\n- input: z\n").expect("replace"),
        "name: x\ncases:\n- input: z\n"
    );
    let crlf = "cases:\r\n  - input: a\r\nname: x\r\n";
    assert_eq!(
        replace_block(crlf, "cases", "cases:\n- input: z\n").expect("replace"),
        "cases:\r\n- input: z\r\nname: x\r\n"
    );
    let e = replace_block("{ name: x, cases: [] }\n", "cases", "cases: []\n")
        .expect_err("flow-style document")
        .to_string();
    assert!(e.contains("cases_file"), "{e}");
}
