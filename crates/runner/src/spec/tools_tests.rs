//! The tool lane's spec keys: structured `expected`, `tools_file` (and its refusals), case `id` /
//! `holdout`, and the loop settings.

use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use super::parse::from_str;
use super::spec_digest;

fn scratch() -> PathBuf {
    let d = std::env::temp_dir().join(format!("lt-spec-tools-{}", lighttrack_core::new_id()));
    std::fs::create_dir_all(&d).expect("scratch dir");
    d
}

fn catalog(desc: &str) -> Value {
    json!({ "schema": "lighttrack-tool-catalog/1", "server": { "name": "pets" }, "tools": [
        { "name": "pets_find", "description": desc,
          "input_schema": { "type": "object", "properties": { "status": { "type": "string" } } },
          "annotations": { "read_only": true, "destructive": false, "idempotent": true, "open_world": true } }
    ]})
}

fn spec(provider_line: &str) -> String {
    format!(
        r#"
name: pets-tools
attempts: 8
mutants: {{ operators: [tool_swap, arg_drop], per_case: 2, must_kill: 0.9 }}
rubric:
  dimensions:
    - {{ key: tool, kind: tool_call, check: {{ part: name }} }}
targets:
  - {provider_line}
    tools_file: tools.json
cases:
  - id: pet-001
    input: "show me sold pets"
    expected: {{ calls: [ {{ name: pets_find, args: {{ status: {{ eq: sold }} }} }} ] }}
  - id: pet-002
    holdout: true
    input: "hello"
    expected: {{ calls: [] }}
"#
    )
}

fn write_catalog(dir: &Path, desc: &str) {
    std::fs::write(dir.join("tools.json"), catalog(desc).to_string()).expect("catalog");
}

#[test]
fn an_object_expected_is_stored_as_compact_sorted_json_and_round_trips() {
    let dir = scratch();
    write_catalog(&dir, "Find pets.");
    let s = from_str(&spec("provider: openai\n    model: gpt-5-mini"), &dir).expect("parses");
    let text = s.cases[0].expected.as_deref().expect("expected");
    assert!(
        !text.contains('\n') && !text.contains(": "),
        "compact: {text}"
    );
    let back: Value = serde_json::from_str(text).expect("json");
    assert_eq!(
        back,
        json!({ "calls": [{ "name": "pets_find", "args": { "status": { "eq": "sold" } } }] })
    );
    assert_eq!(s.cases[0].id.as_deref(), Some("pet-001"));
    assert!(!s.cases[0].holdout && s.cases[1].holdout);
    assert_eq!(s.loop_settings.attempts, 8);
    assert_eq!(s.loop_settings.mutants.per_case, 2);
    assert_eq!(s.loop_settings.mutants.must_kill, 0.9);
    let tools = s.targets[0].tools.as_ref().expect("tools inline");
    assert_eq!(tools.tools[0].name, "pets_find");
}

#[test]
fn the_tools_file_is_part_of_the_digest() {
    let dir = scratch();
    write_catalog(&dir, "Find pets.");
    let a = from_str(&spec("provider: openai\n    model: m"), &dir).unwrap();
    write_catalog(&dir, "Find pets by sale status.");
    let b = from_str(&spec("provider: openai\n    model: m"), &dir).unwrap();
    assert_ne!(
        spec_digest(&a, "j"),
        spec_digest(&b, "j"),
        "rewording a tool is a different measurement"
    );
}

#[test]
fn tools_on_an_http_target_or_a_toolless_provider_are_refused_by_name() {
    let dir = scratch();
    write_catalog(&dir, "Find pets.");
    let e = from_str(&spec("http: https://svc.example.com/eval"), &dir)
        .unwrap_err()
        .to_string();
    assert!(
        e.contains("`tools_file` has no meaning on an `http` target"),
        "{e}"
    );
    let e = format!(
        "{:#}",
        from_str(
            &spec("provider: anthropic\n    model: claude-haiku-4-5"),
            &dir
        )
        .unwrap_err()
    );
    assert!(e.contains("'anthropic'") && e.contains("openrouter"), "{e}");
}

#[test]
fn a_duplicate_case_id_and_a_malformed_constraint_are_refused() {
    let dir = scratch();
    write_catalog(&dir, "Find pets.");
    let dup = spec("provider: openai\n    model: m").replace("pet-002", "pet-001");
    let e = format!("{:#}", from_str(&dup, &dir).unwrap_err());
    assert!(e.contains("`pet-001` is used twice"), "{e}");
    let bad = spec("provider: openai\n    model: m").replace("eq: sold", "eq: sold, any: true");
    let e = format!("{:#}", from_str(&bad, &dir).unwrap_err());
    assert!(e.contains("operators"), "{e}");
}
