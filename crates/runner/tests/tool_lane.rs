//! The tool-call lane end to end, offline: the real `lt-runner bench --spec … --gate` against one
//! loopback stub that plays both the LightTrack API (stateful enough for upsert → run → gate) and an
//! OpenAI-compatible model that answers with `tool_calls`.
//!
//! What it proves: a spec's `tools_file` reaches the provider as an OpenAI `tools` array, the
//! model's tool calls come back through the candidate renderer, the `tool_call` scorer grades them
//! with no judge model, and the gate fails the build on a model that picks the wrong tool.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::Command;
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};

#[derive(Default)]
struct State {
    /// Model behaviour: `false` calls the expected tool, `true` calls a wrong one.
    wrong_tool: bool,
    expected: HashMap<String, Value>,
    projects: Vec<Value>,
    rubrics: Vec<Value>,
    benches: Vec<Value>,
    runs: Vec<Value>,
    chats: Vec<Value>,
}

type Shared = Arc<Mutex<State>>;

fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/mcp")
}

fn read_request(s: &mut TcpStream) -> Option<(String, String, Vec<u8>)> {
    let (mut buf, mut chunk) = (Vec::new(), [0u8; 8192]);
    let head_end = loop {
        let n = s.read(&mut chunk).ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&chunk[..n]);
        if let Some(p) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break p + 4;
        }
    };
    let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
    let len = head
        .lines()
        .find_map(|l| {
            let (k, v) = l.split_once(':')?;
            k.eq_ignore_ascii_case("content-length")
                .then(|| v.trim().parse::<usize>().ok())?
        })
        .unwrap_or(0);
    while buf.len() < head_end + len {
        let n = s.read(&mut chunk).ok()?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
    }
    let mut first = head.lines().next()?.split_whitespace();
    let (method, path) = (first.next()?.to_string(), first.next()?.to_string());
    Some((method, path, buf[head_end..].to_vec()))
}

/// The arguments a correct model would send: every `eq` constraint's value.
fn good_args(call: &Value) -> Value {
    let mut out = serde_json::Map::new();
    for (k, c) in call["args"].as_object().into_iter().flatten() {
        out.insert(k.clone(), c["eq"].clone());
    }
    Value::Object(out)
}

fn chat(st: &mut State, body: Value) -> Value {
    let input = body["messages"]
        .as_array()
        .and_then(|m| m.iter().rev().find(|m| m["role"] == "user"))
        .and_then(|m| m["content"].as_str())
        .unwrap_or_default()
        .to_string();
    let wrong = st.wrong_tool;
    st.chats.push(body);
    let calls = st.expected.get(&input).cloned().unwrap_or(json!([]));
    let message = match calls.as_array().and_then(|c| c.first()) {
        // A negative case (or an input this stub never saw): answer in prose, call nothing.
        None => json!({ "role": "assistant", "content": "I can only help with the pet shop." }),
        Some(call) => {
            let (name, args) = if !wrong {
                (call["name"].clone(), good_args(call))
            } else if call["name"] == "petstore_get_inventory" {
                (json!("petstore_find_pets"), json!({}))
            } else {
                (json!("petstore_get_inventory"), json!({}))
            };
            json!({ "role": "assistant", "content": null, "tool_calls": [{
                "id": "call_1", "type": "function",
                "function": { "name": name, "arguments": args.to_string() },
            }]})
        }
    };
    json!({
        "id": "chatcmpl-stub", "model": body_model(&st.chats),
        "choices": [{ "index": 0, "message": message, "finish_reason": "tool_calls" }],
        "usage": { "prompt_tokens": 40, "completion_tokens": 12, "total_tokens": 52 },
    })
}

fn body_model(chats: &[Value]) -> Value {
    chats.last().map_or(Value::Null, |c| c["model"].clone())
}

fn api(st: &mut State, method: &str, path: &str, body: Value) -> Value {
    let path = path.split('?').next().unwrap_or(path);
    let seg: Vec<&str> = path.trim_start_matches('/').split('/').collect();
    match (method, seg.as_slice()) {
        ("POST", ["v1", "chat", "completions"]) => chat(st, body),
        ("GET", ["v1", "projects"]) => json!(st.projects),
        ("POST", ["v1", "projects"]) => {
            st.projects.push(body.clone());
            body
        }
        ("GET", ["v1", "projects", p, "benchmarks"]) => json!(st
            .benches
            .iter()
            .filter(|b| b["project_id"] == *p)
            .collect::<Vec<_>>()),
        ("POST", ["v1", "projects", p, "rubrics"]) => {
            let mut r = body;
            r["id"] = json!(format!("rub-{}", st.rubrics.len() + 1));
            r["project_id"] = json!(p);
            st.rubrics.push(r.clone());
            r
        }
        ("POST", ["v1", "projects", p, "benchmarks"]) => {
            let b = json!({
                "id": format!("bench-{}", st.benches.len() + 1), "project_id": p,
                "name": body["name"], "rubric": "", "judge_model": body["judge_model"],
                "target": body["targets"], "dataset": body["dataset"],
                "rubric_id": body["rubric_id"], "baseline_score": body["baseline_score"],
                "created_at": "2026-12-14T00:00:00.000000000Z",
            });
            st.benches.push(b.clone());
            b
        }
        ("GET", ["v1", "rubrics", id]) => find(&st.rubrics, id),
        ("GET", ["v1", "benchmarks", id]) => find(&st.benches, id),
        ("GET", ["v1", "benchmarks", id, "runs"]) => json!(st
            .runs
            .iter()
            .filter(|r| r["benchmark_id"] == *id)
            .collect::<Vec<_>>()),
        ("GET", ["v1", "benchmarks", _, "gate"]) => {
            json!({ "judge_trust": { "trust": "unknown" } })
        }
        ("POST", ["v1", "benchmark-runs"]) => {
            let mut r = body;
            r["id"] = json!(format!("run-{}", st.runs.len() + 1));
            st.runs.push(r.clone());
            r
        }
        ("GET", _) => json!([]),
        _ => json!({}),
    }
}

fn find(rows: &[Value], id: &str) -> Value {
    rows.iter()
        .find(|r| r["id"] == id)
        .cloned()
        .unwrap_or(Value::Null)
}

fn serve(state: Shared) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let base = format!("http://{}", listener.local_addr().expect("addr"));
    std::thread::spawn(move || {
        for conn in listener.incoming().flatten() {
            let state = state.clone();
            std::thread::spawn(move || {
                let mut conn = conn;
                let Some((m, p, body)) = read_request(&mut conn) else {
                    return;
                };
                let body = serde_json::from_slice(&body).unwrap_or(Value::Null);
                let out = api(&mut state.lock().unwrap(), &m, &p, body);
                let (status, out) = if out.is_null() {
                    (404, "{}".to_string())
                } else {
                    (200, out.to_string())
                };
                let _ = write!(
                    conn,
                    "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{out}",
                    out.len()
                );
            });
        }
    });
    base
}

/// Run the petstore spec against a stub model; returns the exit code, the stub's state, and the
/// gate report.
fn run(wrong_tool: bool, baseline_score: Option<f64>) -> (i32, State, Value) {
    let tag = if wrong_tool { "wrong" } else { "right" };
    run_edited(tag, wrong_tool, baseline_score, |spec| spec)
}

/// [`run`] on the spec as `edit` leaves it.
fn run_edited(
    tag: &str,
    wrong_tool: bool,
    baseline_score: Option<f64>,
    edit: impl Fn(String) -> String,
) -> (i32, State, Value) {
    let mut st = State {
        wrong_tool,
        ..State::default()
    };
    let cases = std::fs::read_to_string(fixtures().join("cases.petstore.jsonl")).expect("cases");
    for line in cases.lines().filter(|l| !l.trim().is_empty()) {
        let c: Value = serde_json::from_str(line).expect("case line");
        let input = c["input"].as_str().expect("input").to_string();
        st.expected.insert(input, c["expected"]["calls"].clone());
    }
    let state: Shared = Arc::new(Mutex::new(st));
    let base = serve(state.clone());

    // A scratch directory: the spec is copied in (its relative paths point back at the fixtures),
    // optionally with a floor, and the runner runs from here so no developer `.env` is loaded.
    let dir = std::env::temp_dir().join(format!("lt-tool-lane-{}-{tag}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("scratch dir");
    let fx = fixtures().canonicalize().expect("fixtures dir");
    let mut spec = std::fs::read_to_string(fx.join("lighttrack.petstore.yml")).expect("spec");
    for f in ["catalog.petstore.json", "cases.petstore.jsonl"] {
        let abs = fx.join(f).to_string_lossy().replace('\\', "/");
        spec = spec.replace(&format!(": {f}"), &format!(": \"{abs}\""));
    }
    if let Some(b) = baseline_score {
        spec.push_str(&format!("baseline_score: {b}\n"));
    }
    let spec = edit(spec);
    let spec_path = dir.join("lighttrack.yml");
    std::fs::write(&spec_path, spec).expect("write spec");

    let out = Command::new(env!("CARGO_BIN_EXE_lt-runner"))
        .current_dir(&dir)
        .env_remove("LIGHTTRACK_KEY")
        .env("OPENAI_API_KEY", "test-key-not-real")
        .env("LIGHTTRACK_OPENAI_BASE", &base)
        .args(["--base", &base, "bench", "--gate", "--spec"])
        .arg(&spec_path)
        .arg("--report")
        .arg(dir.join("report.json"))
        .output()
        .expect("spawn lt-runner");
    let report: Value = std::fs::read_to_string(dir.join("report.json"))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or(Value::Null);
    let _ = std::fs::remove_dir_all(&dir);
    let code = out.status.code().unwrap_or(-1);
    if ![0, 3, 4].contains(&code) {
        panic!(
            "lt-runner exited {code}\nstdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }
    let st = std::mem::take(&mut *state.lock().unwrap());
    (code, st, report)
}

#[test]
fn tools_reach_the_model_and_tool_calls_are_graded_without_a_judge() {
    let (code, st, report) = run(false, Some(0.9));
    assert_eq!(
        code, 0,
        "a model calling the expected tools passes the gate"
    );
    assert_eq!(st.chats.len(), 12, "one generation per case, no judge call");
    for c in &st.chats {
        assert_eq!(c["tools"].as_array().map(Vec::len), Some(8), "{c}");
        assert_eq!(c["tool_choice"], "auto");
        assert_eq!(c["tools"][0]["type"], "function");
    }
    let run = st.runs.last().expect("a run was recorded");
    assert_eq!(run["mean_score"].as_f64(), Some(1.0), "{run}");
    // The gate report carries the suite's mutation check, computed beside the run for free.
    assert_eq!(report["judge"]["trust"], "not_applicable");
    assert_eq!(report["mutation"]["blind"], json!([]), "{report}");
    assert!(report["mutation"]["by_operator"]["tool_swap"]["n"].as_u64() > Some(0));
    // ...and its tools block: per-case pass by tool, no confusion, no holdout gap.
    let tools = &report["tools"];
    assert_eq!(tools["confusions"], json!([]), "{report}");
    assert_eq!(tools["arg_misses"], json!([]), "{report}");
    let by_tool = tools["by_tool"].as_array().expect("by_tool");
    assert!(by_tool.iter().all(|t| t["pass_rate"] == 1.0), "{tools}");
    let n: u64 = by_tool.iter().filter_map(|t| t["n"].as_u64()).sum();
    assert_eq!(n, 12, "every case is a row: {tools}");
    let gap = &tools["holdout_gap"][0];
    assert_eq!(
        (gap["n_dev"].as_u64(), gap["n_holdout"].as_u64()),
        (Some(9), Some(3))
    );
    assert_eq!(gap["gap"], 0.0, "{tools}");
}

#[test]
fn a_model_that_picks_the_wrong_tool_fails_the_gate() {
    let (code, st, report) = run(true, Some(0.9));
    assert_eq!(
        code, 3,
        "deterministic rubric: a regression fails the build"
    );
    let run = st.runs.last().expect("a run was recorded");
    // Only the two negative cases (answer without calling a tool) can still score.
    let mean = run["mean_score"].as_f64().expect("mean_score");
    assert!(mean < 0.5, "wrong tools must sink the mean: {run}");
    // The report names the confusion the stub plays: every non-inventory request answered with
    // the inventory tool. `find_pets` is expected on three cases (two dev, one held out).
    let top = &report["tools"]["confusions"][0];
    assert_eq!(top["expected"], "petstore_find_pets", "{report}");
    assert_eq!(top["chose"], "petstore_get_inventory");
    assert_eq!(top["n"], 3);
    // Dev 1/9 (the negative) against held out 1/3 (the haiku): the held-out side looks better.
    let gap = &report["tools"]["holdout_gap"][0];
    assert_eq!(
        (gap["dev"].as_f64(), gap["holdout"].as_f64()),
        (Some(0.111), Some(0.333))
    );
}

/// The petstore spec without its arguments dimension: it would pass a call with any argument.
fn without_args(spec: String) -> String {
    let kept: Vec<&str> = spec.lines().filter(|l| !l.contains("tool_args")).collect();
    assert!(
        kept.len() < spec.lines().count(),
        "the fixture lost its tool_args dimension"
    );
    kept.join("\n") + "\n"
}

#[test]
fn a_pass_on_a_blind_suite_is_unverified_and_a_regression_on_it_still_fails() {
    let (code, _, report) = run_edited("blind", false, Some(0.9), without_args);
    assert_eq!(code, 4, "{report}");
    let d = &report["decision"];
    assert_eq!(d["verdict"], "unverified", "{d}");
    let reason = d["reason"].as_str().unwrap_or_default();
    assert!(reason.starts_with("spec_blind: "), "{reason}");
    assert!(reason.contains("arg_drop, arg_perturb"), "{reason}");
    assert_eq!(
        report["mutation"]["blind"],
        json!(["arg_drop", "arg_perturb"])
    );

    let (code, _, report) = run_edited("blind-wrong", true, Some(0.9), without_args);
    assert_eq!(code, 3, "what it did catch is still a regression: {report}");
}

/// A spec that never stated a bar is reported on, not held to one.
#[test]
fn a_blind_suite_with_no_mutants_block_passes_as_it_always_did() {
    let (code, _, report) = run_edited("undeclared", false, Some(0.9), |s| {
        without_args(s).replace("mutants: { per_case: 4, must_kill: 1.0 }", "")
    });
    assert_eq!(code, 0, "{report}");
    assert_eq!(
        report["mutation"]["blind"],
        json!(["arg_drop", "arg_perturb"])
    );
}
