use serde_json::json;

use lighttrack_core::{known_good, ToolCatalog};

use super::siblings::Siblings;
use super::tool_ops::mutants;
use super::{check_with, exit_code, subject, Outcome, Subject};

fn check(s: &crate::spec::ResolvedSpec) -> anyhow::Result<Outcome> {
    check_with(s, None)
}

/// Write a spec (and its cases) into a fresh scratch directory and load it.
pub(super) fn load(tag: &str, spec: &str, cases: &str) -> crate::spec::ResolvedSpec {
    let dir = std::env::temp_dir().join(format!("lt-mutate-{tag}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("cases.jsonl"), cases).unwrap();
    let path = dir.join("spec.yml");
    std::fs::write(&path, spec).unwrap();
    let s = crate::spec::load(path.to_str().unwrap()).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    s
}

fn catalog() -> ToolCatalog {
    ToolCatalog::parse(&json!({
        "schema": "lighttrack-tool-catalog/1", "server": { "name": "s" },
        "tools": [
            { "name": "pets_list", "description": "List pets in the store, filtered by status.",
              "annotations": {} },
            { "name": "pets_search", "description": "Search pets in the store by tag or status.",
              "annotations": {} },
            { "name": "orders_get", "description": "Get one order by its id.", "annotations": {} },
        ],
    }))
    .unwrap()
}

#[test]
fn a_case_is_mutated_by_what_its_expected_is() {
    assert!(matches!(
        subject(Some(r#"{"calls":[]}"#)),
        Subject::Tools(e) if e.is_negative()
    ));
    assert!(matches!(
        subject(Some(r#"{"label":"spam"}"#)),
        Subject::Json(_)
    ));
    assert!(matches!(subject(Some("Paris")), Subject::Text));
    assert!(matches!(subject(None), Subject::Text));
}

#[test]
fn tool_swap_picks_the_most_similar_tool_and_every_operator_respects_per_case() {
    let cat = catalog();
    let sib = Siblings::new(Some(&cat), &[]);
    let exp = lighttrack_core::ExpectedCalls::parse(
        &json!({ "calls": [{ "name": "pets_list", "args": {
            "status": { "eq": "sold" }, "limit": { "any": true }, "tag": { "present": true } } }] })
        .to_string(),
    )
    .unwrap();
    let good = known_good(&exp, Some(&cat)).unwrap();
    let all = mutants(&exp, &good, &sib, "sold pets", 1);
    let swap = all.iter().find(|m| m.operator == "tool_swap").unwrap();
    assert_eq!(swap.what, "pets_list -> pets_search");
    for op in [
        "tool_swap",
        "arg_drop",
        "arg_perturb",
        "extra_call",
        "no_call",
    ] {
        assert_eq!(all.iter().filter(|m| m.operator == op).count(), 1, "{op}");
    }
    // A negative case gets only the spurious call, to the tool the request reads most like.
    let neg = lighttrack_core::ExpectedCalls::parse(r#"{"calls":[]}"#).unwrap();
    let kg = known_good(&neg, Some(&cat)).unwrap();
    let m = mutants(&neg, &kg, &sib, "get my order", 4);
    assert_eq!(m.len(), 1);
    assert_eq!(m[0].what, "called orders_get");
}

const TOOLS_SPEC: &str = r#"
name: s
rubric:
  threshold: 1.0
  dimensions:
    - { key: n, kind: tool_call, weight: 2, floor: 1, check: { part: name } }
cases_file: cases.jsonl
targets: [{ provider: openai, model: m }]
"#;

#[test]
fn a_rubric_that_checks_only_names_is_blind_to_arguments_and_extra_calls() {
    let cases = concat!(
        r#"{"id":"a","input":"x","expected":{"calls":[{"name":"t1","args":{"q":{"eq":"v"}}}]}}"#,
        "\n",
        r#"{"id":"b","input":"y","expected":{"calls":[{"name":"t2"}]}}"#,
        "\n",
    );
    let o = check(&load("names", TOOLS_SPEC, cases)).unwrap();
    let blind = o.blind();
    assert!(
        blind.contains(&"arg_drop") && blind.contains(&"arg_perturb"),
        "{blind:?}"
    );
    assert!(blind.contains(&"extra_call"), "{blind:?}");
    assert!(
        !blind.contains(&"tool_swap") && !blind.contains(&"no_call"),
        "{blind:?}"
    );
    assert_eq!(exit_code(&o), 4);
}

#[test]
fn a_case_that_cannot_be_satisfied_is_a_spec_error() {
    let cases = r#"{"id":"r","input":"x","expected":{"calls":[{"name":"t","args":{"o":{"regex":"^o-\\d+$"}}}]}}"#;
    let o = check(&load("unsat", TOOLS_SPEC, cases)).unwrap();
    assert_eq!(o.unsynthesizable.len(), 1);
    assert!(
        o.unsynthesizable[0].1.contains("example"),
        "{:?}",
        o.unsynthesizable
    );
    assert_eq!(exit_code(&o), 1);
}

#[test]
fn json_documents_are_mutated_field_by_field() {
    let spec = r#"
name: j
rubric:
  dimensions: [{ key: doc, kind: exact }]
cases_file: cases.jsonl
targets: [{ provider: openai, model: m }]
"#;
    let cases = concat!(
        r#"{"id":"a","input":"x","expected":{"label":"spam","score":2}}"#,
        "\n",
        r#"{"id":"b","input":"y","expected":{"label":"ham","score":1}}"#,
        "\n",
    );
    let o = check(&load("json", spec, cases)).unwrap();
    let get = |op: &str| {
        o.by_operator
            .iter()
            .find(|(k, _)| *k == op)
            .unwrap()
            .1
            .clone()
    };
    let (drop, swap) = (get("json/field_drop"), get("json/label_swap"));
    assert_eq!((drop.n, drop.killed), (4, 4));
    assert_eq!((swap.n, swap.killed), (4, 4));
    assert_eq!(exit_code(&o), 0);
}

#[test]
fn an_unknown_operator_is_refused_when_the_spec_loads() {
    let dir = std::env::temp_dir().join(format!("lt-mutate-ops-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("spec.yml");
    let spec = TOOLS_SPEC.replace(
        "name: s\n",
        "name: s\nmutants: { operators: [tool_swop] }\n",
    );
    std::fs::write(dir.join("cases.jsonl"), r#"{"input":"x","expected":"y"}"#).unwrap();
    std::fs::write(&path, spec).unwrap();
    let err = crate::spec::load(path.to_str().unwrap()).unwrap_err();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(format!("{err:#}").contains("tool_swop"), "{err:#}");
}

#[test]
fn a_lane_two_spec_perturbs_results_and_only_the_result_part_kills_them() {
    let spec = |dims: &str| {
        format!(
            "name: r\nrubric:\n  threshold: 1.0\n  dimensions:\n{dims}\ncases_file: cases.jsonl\n\
             targets: [{{ label: harness, http: \"http://127.0.0.1:9/eval\" }}]\n"
        )
    };
    let cases = r#"{"id":"g","input":"x","expected":{"calls":[{"name":"get","args":{"id":{"eq":7}},"result":{"/name":{"eq":"Rex"},"/n":{"range":{"min":1}}}}],"answer":"Rex"}}"#;
    let with_result = spec(
        "    - { key: n, kind: tool_call, floor: 1, check: { part: name } }\n    \
         - { key: r, kind: tool_call, check: { part: result } }",
    );
    let o = check(&load("lane2", &with_result, cases)).unwrap();
    let t = &o
        .by_operator
        .iter()
        .find(|(k, _)| *k == "result_perturb")
        .unwrap()
        .1;
    assert_eq!((t.n, t.killed), (2, 2), "{:?}", t.survivors);
    assert!(o.unsynthesizable.is_empty(), "{:?}", o.unsynthesizable);
    let without = spec("    - { key: n, kind: tool_call, floor: 1, check: { part: name } }");
    let o = check(&load("lane2-blind", &without, cases)).unwrap();
    assert!(o.blind().contains(&"result_perturb"), "{:?}", o.blind());
}
