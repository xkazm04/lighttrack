use serde_json::{json, Value};

use lighttrack_core::ToolCatalog;

use super::{check, init, SkeletonOptions, Suite};

fn catalog() -> ToolCatalog {
    let tool = |name: &str, desc: &str, required: Value| {
        json!({ "name": name, "description": desc, "annotations": {},
            "input_schema": { "type": "object", "additionalProperties": false, "required": required,
                "properties": { "pet_id": { "type": "string" }, "status": { "enum": ["available", "sold"] },
                                "quantity": { "type": "integer" } } } })
    };
    ToolCatalog::parse(&json!({
        "schema": "lighttrack-tool-catalog/1", "server": { "name": "petstore-mcp" },
        "tools": [
            tool("pets_list", "List the pets in the store, filtered by their sale status.", json!([])),
            tool("pets_search", "List the pets in the store, filtered by their sale status or tag.", json!([])),
            tool("order_place", "Place an order for one pet.", json!(["pet_id", "quantity"])),
        ],
    }))
    .unwrap()
}

#[test]
fn the_skeleton_has_every_slot_kind_and_a_seeded_holdout_share() {
    let cat = catalog();
    let o = SkeletonOptions {
        workflows: vec![("buy".into(), vec!["pets_list".into(), "order_place".into()])],
        ..SkeletonOptions::default()
    };
    let sk = init(&cat, &o);
    let inputs: Vec<&str> = sk
        .cases
        .iter()
        .map(|c| c["input"].as_str().unwrap())
        .collect();
    for kind in [
        "(direct)",
        "(paraphrase)",
        "(indirect)",
        "(confusable)",
        "(multi)",
        "(negative)",
    ] {
        assert!(inputs.iter().any(|i| i.contains(kind)), "no {kind} slot");
    }
    // 3 tools x 3 + 1 confusable pair + 1 multi = 11 slots, then ceil(11 / 9) = 2 negatives.
    assert_eq!(sk.cases.len(), 13);
    let held: Vec<&str> = sk
        .cases
        .iter()
        .filter(|c| c["holdout"] == true)
        .map(|c| c["id"].as_str().unwrap())
        .collect();
    assert_eq!(held.len(), 4, "ceil(13 x 0.25)");
    assert_eq!(sk.cases[0]["id"], "petstore-001");
    let order = sk
        .cases
        .iter()
        .find(|c| c["expected"]["calls"][0]["name"] == "order_place")
        .unwrap();
    assert_eq!(
        order["expected"]["calls"][0]["args"]["quantity"],
        json!({ "eq": "TODO" })
    );
    let multi = sk
        .cases
        .iter()
        .find(|c| c["expected"]["order"] == "exact")
        .unwrap();
    assert_eq!(multi["expected"]["calls"].as_array().unwrap().len(), 2);
    // Same seed, same file; another seed, another draw.
    assert_eq!(init(&cat, &o).cases_jsonl(), sk.cases_jsonl());
    let other = init(&cat, &SkeletonOptions { seed: 7, ..o });
    let held7: Vec<&str> = other
        .cases
        .iter()
        .filter(|c| c["holdout"] == true)
        .map(|c| c["id"].as_str().unwrap())
        .collect();
    assert_ne!(held, held7);
    assert!(
        sk.spec_yaml.contains("kind: tool_call") && sk.spec_yaml.contains("tools_file: tools.json")
    );
}

fn suite(cases: Vec<Value>) -> Suite {
    Suite {
        spec: json!({}),
        catalog: catalog(),
        cases,
    }
}

fn rules(cases: Vec<Value>) -> Vec<(String, String)> {
    check(&suite(cases), 0.25)
        .into_iter()
        .filter(|f| f.is_error())
        .map(|f| (f.rule, f.at))
        .collect()
}

fn case(id: &str, input: &str, calls: Value) -> Value {
    json!({ "id": id, "input": input, "expected": { "calls": calls } })
}

/// A suite that passes: every tool covered, one negative, one held out.
fn good() -> Vec<Value> {
    let mut cs = vec![
        case(
            "a",
            "Which pets can I still buy?",
            json!([{ "name": "pets_list", "args": { "status": { "eq": "available" } } }]),
        ),
        case(
            "b",
            "Anything tagged siamese?",
            json!([{ "name": "pets_search" }]),
        ),
        case(
            "c",
            "Two of pet 4410, please.",
            json!([{ "name": "order_place", "args": { "pet_id": { "eq": "4410" }, "quantity": { "eq": 2 } } }]),
        ),
        case("d", "Write me a haiku about goldfish.", json!([])),
    ];
    cs[3]["holdout"] = json!(true);
    cs
}

#[test]
fn a_written_suite_has_no_errors() {
    assert_eq!(rules(good()), Vec::<(String, String)>::new());
}

#[test]
fn each_rule_fires_on_its_own_defect() {
    let mut cs = good();
    cs[0]["id"] = json!("b");
    assert!(rules(cs).contains(&("MF-EVAL-ID".into(), "case b".into())));

    let mut cs = good();
    cs[1]["input"] = json!("TODO(direct): ...");
    assert!(rules(cs).iter().any(|r| r.0 == "MF-EVAL-TODO"));

    let mut cs = good();
    cs[2]["expected"]["calls"][0]["args"]["quantity"] = json!({ "eq": "two" });
    assert!(
        rules(cs).iter().any(|r| r.0 == "MF-EVAL-ARGS"),
        "a string for an integer"
    );
    let mut cs = good();
    cs[0]["expected"]["calls"][0]["args"]["status"] = json!({ "eq": "lost" });
    assert!(
        rules(cs).iter().any(|r| r.0 == "MF-EVAL-ARGS"),
        "outside the enum"
    );
    let mut cs = good();
    cs[0]["expected"]["calls"][0]["args"]["colour"] = json!({ "eq": "red" });
    assert!(
        rules(cs).iter().any(|r| r.0 == "MF-EVAL-ARGS"),
        "undeclared argument"
    );
    let mut cs = good();
    cs[0]["expected"]["calls"][0]["name"] = json!("pets_lisst");
    assert!(
        rules(cs).iter().any(|r| r.0 == "MF-EVAL-ARGS"),
        "unknown tool"
    );

    let mut cs = good();
    cs.remove(1);
    let r = rules(cs);
    assert!(
        r.contains(&("MF-EVAL-COVER".into(), "pets_search".into())),
        "{r:?}"
    );

    let mut cs = good();
    cs[3] = case("d", "Pull up order 9.", json!([{ "name": "pets_list" }]));
    cs[3]["holdout"] = json!(true);
    for i in 0..6 {
        cs.push(case(
            &format!("x{i}"),
            &format!("Show me pets, page {i}."),
            json!([{ "name": "pets_list" }]),
        ));
    }
    assert!(rules(cs).iter().any(|r| r.0 == "MF-EVAL-NEG"));

    let mut cs = good();
    cs[3].as_object_mut().unwrap().remove("holdout");
    assert!(rules(cs).iter().any(|r| r.0 == "MF-EVAL-HOLDOUT"));
    let mut cs = good();
    cs[0]["holdout"] = json!(false);
    assert!(
        rules(cs).iter().any(|r| r.0 == "MF-EVAL-HOLDOUT"),
        "never write false"
    );
}

#[test]
fn an_uncovered_tool_names_its_confusable_partner() {
    let mut cs = good();
    cs.remove(1);
    let f = check(&suite(cs), 0.25);
    let cover = f
        .iter()
        .find(|f| f.rule == "MF-EVAL-COVER" && f.at == "pets_search")
        .unwrap();
    assert!(cover.message.contains("pets_list"), "{}", cover.message);
}

#[test]
fn a_result_constraint_on_a_destructive_tool_is_refused_once_by_name() {
    // The test catalog states no annotations, so MCP's defaults make every tool destructive.
    let mut cs = good();
    cs[2]["expected"]["calls"][0]["result"] = json!({ "/order_id": { "present": true } });
    let r = rules(cs);
    assert!(
        r.contains(&("MF-EVAL-INTENT".into(), "case c".into())),
        "{r:?}"
    );
    assert!(
        !r.iter().any(|x| x.0 == "MF-EVAL-ARGS" && x.1 == "case c"),
        "reported once, as an intent: {r:?}"
    );
}

#[test]
fn the_lane_two_spec_targets_the_harness_and_judges_the_answer() {
    let sk = init(&catalog(), &SkeletonOptions::default());
    let spec: Value = serde_norway::from_str(&sk.results_yaml).unwrap();
    assert_eq!(spec["name"], "petstore-results");
    assert_eq!(spec["targets"][0]["http"], "http://127.0.0.1:8788/eval");
    assert_eq!(spec["cases_file"], "cases.jsonl");
    let dims = spec["rubric"]["dimensions"].as_array().unwrap();
    let key = |k: &str| dims.iter().find(|d| d["key"] == k).unwrap().clone();
    assert_eq!(key("tool_result")["check"]["part"], "result");
    // `answer_correct` is the one model-judged dimension (no `kind` = llm).
    assert!(key("answer_correct").get("kind").is_none());
}
