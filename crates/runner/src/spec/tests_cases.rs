//! The mined-case keys (track residue): a two-key case is unchanged, the added keys parse onto
//! `BenchmarkCase`, and a case that names an event is resolved, checked, or counted unresolved.

use std::path::Path;

use serde_json::{json, Value};

use lighttrack_core::CaseClass;

use super::parse::{from_str, load};
use super::{holds_partial, resolve_sources, sha256_text, spec_digest, unresolved_extra};
use crate::mine::tests_api::{cli, gate, scratch, spec_text, start};

/// The digest of `examples/eval-gate/lighttrack.yml` as `main` computed it before this track
/// (683eb93). The example is a two-key-case spec; if this moves, every baseline written against a
/// spec like it is orphaned.
const EVAL_GATE_DIGEST: &str = "5707a4a3777d19b977d192d8307cb00e81293450281e9cbd2744d974796d9537";

fn head(cases: &str) -> String {
    spec_text("http://127.0.0.1:1", cases)
}

fn parse(cases: &str) -> anyhow::Result<super::ResolvedSpec> {
    from_str(&head(cases), Path::new("."))
}

#[test]
fn the_example_specs_digest_is_the_one_main_computed() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../examples/eval-gate/lighttrack.yml"
    );
    let s = load(path).expect("the example spec loads");
    assert!(s.sources.is_empty());
    assert_eq!(spec_digest(&s, "any-model"), EVAL_GATE_DIGEST);
}

#[test]
fn a_two_key_case_serialises_as_the_two_keys_it_has() {
    let s = parse("cases:\n  - { input: \"2+2?\", expected: 4 }\n").expect("parses");
    assert_eq!(
        json!(s.cases),
        json!([{ "input": "2+2?", "expected": "4" }])
    );
    assert!(s.sources.is_empty());
}

const MINED: &str = r#"cases:
  - { input: "2+2?", expected: 4 }
  - id: mined-0a1b2c3d4e5f
    input: "issue 7"
    expected: '{"kind":"bug"}'
    source: { event: ev-7, sha256: 9F86D081884C7D659A2FEAA0C55AD015A3BF4F1B2B0B822CD15D6C15B0F00A08 }
    tier: hard
    mined: { signal: judge_vs_outcome, at: "2026-12-14T00:00:00Z" }
    ref: v1.2.0
    env: { FIXTURE: small, RETRIES: 2 }
"#;

#[test]
fn the_mined_keys_land_on_the_case_and_mined_is_provenance_only() {
    let s = parse(MINED).expect("parses");
    let c = &s.cases[1];
    assert_eq!(c.id.as_deref(), Some("mined-0a1b2c3d4e5f"));
    assert_eq!(c.source_event_id.as_deref(), Some("ev-7"));
    assert_eq!(c.tier, Some(CaseClass::Hard));
    assert_eq!(c.git_ref.as_deref(), Some("v1.2.0"));
    let env = c.env.as_ref().expect("env");
    assert_eq!(env["FIXTURE"], "small");
    assert_eq!(env["RETRIES"], "2", "a YAML number is the text it spells");
    // The text is in the file, so there is nothing to fetch.
    assert!(s.sources.is_empty());
    let wire = json!(c);
    assert_eq!(wire["ref"], json!("v1.2.0"));
    assert!(wire.get("mined").is_none() && wire.get("source").is_none());

    // Re-mining the same case later does not change what the spec measures.
    let later = MINED.replace("2026-12-14T00:00:00Z", "2027-01-01T00:00:00Z");
    assert_eq!(
        spec_digest(&s, "m"),
        spec_digest(&parse(&later).expect("parses"), "m")
    );
    // Adding a case does.
    let authored = parse("cases:\n  - { input: \"2+2?\", expected: 4 }\n").expect("parses");
    assert_ne!(spec_digest(&s, "m"), spec_digest(&authored, "m"));
}

#[test]
fn a_bad_mined_key_is_refused_by_name() {
    let sha = "a".repeat(64);
    let cases: Vec<(String, &str)> = vec![
        (
            "cases:\n  - { id: a, input: x }\n  - { id: a, input: y }\n".into(),
            "already another case's",
        ),
        (
            "cases:\n  - { id: \"\", input: x }\n".into(),
            "`id` must not be empty",
        ),
        (
            "cases:\n  - { input: x, tier: holdout }\n".into(),
            "separating, hard, saturated",
        ),
        (
            "cases:\n  - { source: { event: e1 } }\n".into(),
            "needs `source.sha256`",
        ),
        (
            "cases:\n  - { source: { event: e1, sha256: abc } }\n".into(),
            "64 hex characters",
        ),
        (
            format!("cases:\n  - {{ source: {{ event: e1, sha256: {sha}, text: x }} }}\n"),
            "unknown key `text`",
        ),
        (
            "cases:\n  - { expected: y }\n".into(),
            "`input` is required",
        ),
        (
            "cases:\n  - { input: x, env: { \"1BAD\": y } }\n".into(),
            "not an environment variable name",
        ),
        (
            "cases:\n  - { input: x, mined: { at: now } }\n".into(),
            "`signal` is required",
        ),
        (
            // `holdout` became a case key at the merge (mcp-forge's, contract §1.1); a value that
            // is not a bool is still refused by name.
            "cases:\n  - { input: x, holdout: yes-please }\n".into(),
            "`holdout` must be true or false",
        ),
    ];
    for (text, want) in cases {
        let e = format!("{:#}", parse(&text).expect_err(&text));
        assert!(e.contains(want), "{text}\n  -> {e}");
    }
    // And `holdout: true` is its own axis: it never reads as, or sets, a tier.
    let s = parse("cases:\n  - { input: x, holdout: true }\n").expect("holdout is a case key");
    assert!(s.cases[0].holdout && s.cases[0].tier.is_none());
}

fn sourced(event: &str, input_sha_of: &str) -> String {
    format!(
        "  - id: from-{event}\n    expected: \"yes\"\n    source: {{ event: {event}, sha256: {} }}\n",
        sha256_text(input_sha_of)
    )
}

#[test]
fn an_event_sourced_case_is_in_the_digest_as_the_file_states_it() {
    let a = parse(&format!("cases:\n{}", sourced("ev-1", "issue 1"))).expect("parses");
    assert_eq!(a.sources.len(), 1);
    assert_eq!(a.cases[0].input, "", "no text until it is fetched");
    let b = parse(&format!("cases:\n{}", sourced("ev-1", "issue ONE"))).expect("parses");
    assert_ne!(
        spec_digest(&a, "m"),
        spec_digest(&b, "m"),
        "the hash the input must have is part of what the spec measures"
    );
}

#[test]
fn sources_are_fetched_checked_and_the_rest_are_dropped_and_named() {
    let (api, base) = start();
    {
        let mut ev = api.events.lock().unwrap();
        ev.insert("ev-ok".into(), json!({ "id": "ev-ok", "input": "issue 1" }));
        ev.insert(
            "ev-chat".into(),
            json!({ "id": "ev-chat", "input": { "system": "Triage.",
                    "messages": [{ "role": "user", "content": "issue 2" }] } }),
        );
        ev.insert(
            "ev-moved".into(),
            json!({ "id": "ev-moved", "input": "edited" }),
        );
    }
    let cases = format!(
        "cases:\n  - {{ input: authored, expected: \"yes\" }}\n{}{}{}{}",
        sourced("ev-gone", "issue 0"),
        sourced("ev-ok", "issue 1"),
        sourced("ev-moved", "issue 3"),
        sourced("ev-chat", "issue 2"),
    );
    let mut s = from_str(&spec_text(&base, &cases), Path::new(".")).expect("parses");
    let http = crate::http::client().expect("client");
    let unresolved = resolve_sources(&cli(&base), &http, &mut s);

    let inputs: Vec<&str> = s.cases.iter().map(|c| c.input.as_str()).collect();
    assert_eq!(inputs, ["authored", "issue 1", "issue 2"]);
    assert!(s.sources.is_empty());
    let named: Vec<(usize, &str)> = unresolved
        .iter()
        .map(|u| (u.case, u.event.as_str()))
        .collect();
    assert_eq!(named, [(2, "ev-gone"), (4, "ev-moved")]);
    assert!(
        unresolved[0].why.contains("no such event"),
        "{}",
        unresolved[0].why
    );
    assert!(
        unresolved[1].why.contains("sha256"),
        "{}",
        unresolved[1].why
    );
    assert_eq!(unresolved[0].name(), "case 2 ('from-ev-gone')");
}

#[test]
fn a_run_with_unresolved_cases_is_partial_unless_it_was_stopped() {
    assert_eq!(unresolved_extra(0), None);
    let extra = unresolved_extra(2).expect("extra");
    assert_eq!(extra, json!({ "unresolved": 2, "partial": true }));
    for status in ["passed", "regressed", "no_baseline"] {
        assert!(holds_partial(Some(&extra), status), "{status}");
    }
    assert!(!holds_partial(Some(&extra), "cancelled"));
    assert!(!holds_partial(None, "passed"));
}

struct Gated {
    code: i32,
    report: Value,
    runs: Vec<Value>,
    asked: Vec<String>,
}

fn gated(cases: &str) -> Gated {
    let (api, base) = start();
    let dir = scratch("unresolved");
    let path = dir.join("lighttrack.yml");
    std::fs::write(&path, spec_text(&base, cases)).expect("write spec");
    let (code, report) = gate(&base, path.to_str().expect("path"), None, None);
    let out = Gated {
        code,
        report,
        runs: api.runs.lock().unwrap().clone(),
        asked: api.asked.lock().unwrap().clone(),
    };
    std::fs::remove_dir_all(&dir).ok();
    out
}

/// The acceptance case: a mined spec on a server that was started empty (the Action's).
#[test]
fn an_event_sourced_case_on_an_empty_server_is_unresolved_partial_and_exit_4() {
    let g = gated(&format!(
        "cases:\n  - {{ id: authored, input: \"2+2?\", expected: \"4\" }}\n{}",
        sourced("ev-not-here", "issue 9")
    ));
    assert_eq!(g.code, 4, "unverified, not passed: {}", g.report);
    assert_eq!(g.asked, ["2+2?"], "the case that could run did");
    assert_eq!(g.runs.len(), 1);
    let run = &g.runs[0];
    assert_eq!(run["status"], json!("partial"), "{run}");
    assert_eq!(run["report"]["unresolved"], json!(1));
    assert_eq!(run["report"]["partial"], json!(true));
    assert_eq!(run["report"]["cases"][0]["id"], json!("authored"));

    assert_eq!(g.report["unresolved"], json!(1));
    assert_eq!(g.report["partial"], json!(true));
    assert_eq!(g.report["decision"]["verdict"], json!("unverified"));
    let reason = g.report["decision"]["reason"].as_str().unwrap_or("");
    assert!(reason.contains("could not be resolved"), "{reason}");
    let caveats = g.report["caveats"].to_string();
    assert!(
        caveats.contains("ev-not-here") && caveats.contains("from-ev-not-here"),
        "{caveats}"
    );
}

#[test]
fn a_spec_with_no_resolvable_case_runs_nothing_and_still_exits_4() {
    let g = gated(&format!("cases:\n{}", sourced("ev-not-here", "issue 9")));
    assert_eq!(g.code, 4);
    assert!(g.runs.is_empty() && g.asked.is_empty());
    assert_eq!(
        g.report,
        Value::Null,
        "nothing ran, so there is no report to write"
    );
}
