//! The tool lane on a Claude target: the petstore suite, with only its target's provider and model
//! changed, tried against a mock Messages API on a loopback port. No call leaves this machine.

mod stub;

use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Command;

use serde_json::{json, Value};

fn fixture(name: &str) -> String {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/mcp");
    std::fs::read_to_string(dir.join(name)).expect("fixture")
}

/// Each case's request, with the calls a correct model makes for it.
fn expected() -> HashMap<String, Value> {
    let cases = fixture("cases.petstore.jsonl");
    let rows = cases.lines().filter(|l| !l.trim().is_empty());
    rows.map(|l| {
        let c: Value = serde_json::from_str(l).expect("case");
        let input = c["input"].as_str().expect("input").to_string();
        (input, c["expected"]["calls"].clone())
    })
    .collect()
}

/// What Claude would answer, in the Messages API's shape: the expected call, or prose.
fn claude(expected: &HashMap<String, Value>, body: &Value) -> Value {
    let input = body["messages"][0]["content"].as_str().unwrap_or_default();
    let call = expected.get(input).and_then(|c| c.get(0));
    let (stop, block) = match call {
        None => (
            "end_turn",
            json!({ "type": "text", "text": "I can only help with the pet shop." }),
        ),
        Some(c) => {
            let args = c["args"].as_object().into_iter().flatten();
            let input: serde_json::Map<String, Value> =
                args.map(|(k, v)| (k.clone(), v["eq"].clone())).collect();
            (
                "tool_use",
                json!({ "type": "tool_use", "id": "toolu_1", "name": c["name"], "input": input }),
            )
        }
    };
    json!({ "type": "message", "role": "assistant", "model": body["model"], "stop_reason": stop,
        "content": [block], "usage": { "input_tokens": 400, "output_tokens": 30 } })
}

/// `lt-runner <args> --spec` on the petstore suite with a Claude target; the exit code, its output
/// and the requests the mock got.
fn run(tag: &str, args: &[&str], key: Option<&str>) -> (i32, String, Vec<stub::Request>) {
    let dir = std::env::temp_dir().join(format!("lt-claude-{tag}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("scratch dir");
    let spec = fixture("lighttrack.petstore.yml")
        .replace("provider: openai", "provider: anthropic")
        .replace("model: gpt-5.4-mini", "model: claude-haiku-4-5");
    std::fs::write(dir.join("lighttrack.yml"), spec).expect("write");
    for f in ["catalog.petstore.json", "cases.petstore.jsonl"] {
        std::fs::write(dir.join(f), fixture(f)).expect("write");
    }
    let known = expected();
    let (base, log) = stub::serve(move |r| {
        let messages = r.method == "POST" && r.path == "/v1/messages";
        messages.then(|| claude(&known, &r.body))
    });
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_lt-runner"));
    cmd.current_dir(&dir)
        .env_remove("LIGHTTRACK_KEY")
        .env_remove("ANTHROPIC_API_KEY")
        .env("LIGHTTRACK_ANTHROPIC_BASE", &base)
        .args(["--base", "http://127.0.0.1:9"])
        .args(args)
        .args(["--spec", "lighttrack.yml"]);
    if let Some(k) = key {
        cmd.env("ANTHROPIC_API_KEY", k);
    }
    let out = cmd.output().expect("spawn lt-runner");
    let attempted = dir.join(".lighttrack/attempts").exists();
    assert_eq!(attempted, args[0] == "try" && key.is_some(), "{args:?}");
    let _ = std::fs::remove_dir_all(&dir);
    let text = [out.stdout, out.stderr].map(|b| String::from_utf8_lossy(&b).to_string());
    let seen = log.lock().expect("log").clone();
    (out.status.code().unwrap_or(-1), text.join("\n"), seen)
}

#[test]
fn the_petstore_suite_runs_on_the_anthropic_api_with_only_its_target_changed() {
    let (code, text, seen) = run("try", &["try", "--json"], Some("test-key-not-real"));
    assert_eq!(code, 0, "{text}");
    let line = text.lines().find(|l| l.starts_with('{')).expect("verdict");
    let v: Value = serde_json::from_str(line).expect("json");
    assert_eq!(v["targets"][0]["pass"], 1.0, "{v}");
    assert_eq!(v["n"].as_u64(), Some(seen.len() as u64), "{v}");
    for r in &seen {
        assert_eq!(r.body["tools"].as_array().map(Vec::len), Some(8));
        assert!(r.body["tools"][0]["input_schema"].is_object());
        assert_eq!(r.body["tool_choice"], json!({ "type": "auto" }));
    }
}

/// Checking a spec makes no call, so it needs no key; running it does, and says so before the first
/// case rather than grading `claude -p`'s prose as a choice of tool.
#[test]
fn without_a_key_the_spec_still_checks_and_the_run_is_refused_by_name() {
    let (code, text, seen) = run("check", &["spec", "check"], None);
    assert_eq!((code, seen.len()), (0, 0), "{text}");
    let (code, text, seen) = run("keyless", &["try", "--json"], None);
    assert_eq!((code, seen.len()), (1, 0), "{text}");
    assert!(text.contains("ANTHROPIC_API_KEY"), "{text}");
}
