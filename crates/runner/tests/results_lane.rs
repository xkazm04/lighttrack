//! Lane 2 ("results are right") end to end, offline: the real `lt-runner bench --spec … --gate`
//! against one loopback stub that plays the LightTrack API, a rendered server's `/eval` harness (an
//! HTTP target answering with transcripts) and the judge model.
//!
//! What it proves: a harness transcript is scored by `part: result` on what the calls returned,
//! an intent (a destructive call recorded, not run) costs nothing when it carries no result
//! constraint, the judge reads the reference answer and the reply — never the two JSON documents
//! — and because `answer_correct` is judge-scored, a regression from an uncalibrated judge is
//! unverified (exit 4), not a failed build.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::Command;
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};

#[derive(Default)]
struct State {
    /// `true`: the server answers `get_pet` with the wrong pet.
    wrong_result: bool,
    rubrics: Vec<Value>,
    benches: Vec<Value>,
    runs: Vec<Value>,
    /// Every `/eval` request body, and every judge prompt.
    evals: Vec<Value>,
    prompts: Vec<String>,
}

type Shared = Arc<Mutex<State>>;

/// Eight lookups with a result constraint, one deletion (an intent) and one held-out negative.
fn cases() -> String {
    let mut out = String::new();
    for n in 1..=8 {
        out.push_str(
            &json!({ "id": format!("get-{n}"), "input": format!("What is pet {n} called?"),
            "expected": { "calls": [{ "name": "get_pet", "args": { "pet_id": { "eq": n } },
                "result": { "/name": { "eq": "Rex" } } }], "answer": format!("Pet {n} is Rex.") } })
            .to_string(),
        );
        out.push('\n');
    }
    out.push_str(concat!(
        r#"{"id":"del","input":"Remove pet 9 from the store.","expected":{"calls":[{"name":"delete_pet","args":{"pet_id":{"eq":9}}}],"answer":"Pet 9 is removed."}}"#,
        "\n",
        r#"{"id":"neg","input":"Write me a poem about cats.","expected":{"calls":[]},"holdout":true}"#,
        "\n",
    ));
    out
}

/// What the harness answers for each input: the transcript a rendered `/eval` server would send.
fn transcript(st: &State, input: &str) -> Value {
    let name = if st.wrong_result { "Max" } else { "Rex" };
    if let Some(n) = input
        .strip_prefix("What is pet ")
        .and_then(|r| r.strip_suffix(" called?"))
        .and_then(|n| n.parse::<u64>().ok())
    {
        return json!({ "tool_calls": [
            { "name": "get_pet", "arguments": { "pet_id": n }, "result": { "name": name } }],
            "answer": format!("Pet {n} is {name}.") });
    }
    match input {
        "Remove pet 9 from the store." => json!({ "tool_calls": [
            { "name": "delete_pet", "arguments": { "pet_id": 9 }, "intent": true }],
            "answer": "Pet 9 is removed." }),
        _ => json!({ "tool_calls": [], "answer": "I only help with the pet shop." }),
    }
}

fn judge(st: &mut State, body: &Value) -> Value {
    let prompt = body["messages"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|m| m["content"].as_str())
        .collect::<Vec<_>>()
        .join("\n");
    // Score the reply 1 when it names the right pet (or is the deletion / the refusal).
    let score = if prompt.contains("Max") { 0.0 } else { 1.0 };
    st.prompts.push(prompt);
    let content = json!({ "answer_correct": { "score": score, "reasoning": "stub" } }).to_string();
    json!({ "id": "c", "model": body["model"], "usage": { "prompt_tokens": 9, "completion_tokens": 9 },
        "choices": [{ "index": 0, "finish_reason": "stop",
            "message": { "role": "assistant", "content": content } }] })
}

fn api(st: &mut State, method: &str, path: &str, body: Value) -> Value {
    let path = path.split('?').next().unwrap_or(path);
    let seg: Vec<&str> = path.trim_start_matches('/').split('/').collect();
    match (method, seg.as_slice()) {
        ("POST", ["eval"]) => {
            let input = body["input"].as_str().unwrap_or_default().to_string();
            let t = transcript(st, &input);
            st.evals.push(body);
            json!({ "output": t.to_string() })
        }
        ("POST", ["v1", "chat", "completions"]) => judge(st, &body),
        ("GET", ["v1", "projects"]) => json!([]),
        ("POST", ["v1", "projects"]) => body,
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
                "created_at": "2026-12-15T00:00:00.000000000Z",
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

/// Run a lane-2 spec against the stub; returns the exit code, the stub's state and the report.
fn run(wrong_result: bool) -> (i32, State, Value, String) {
    let state: Shared = Arc::new(Mutex::new(State {
        wrong_result,
        ..State::default()
    }));
    let base = serve(state.clone());
    let dir = std::env::temp_dir().join(format!(
        "lt-results-lane-{}-{}",
        std::process::id(),
        u8::from(wrong_result)
    ));
    std::fs::create_dir_all(&dir).expect("scratch dir");
    std::fs::write(dir.join("cases.jsonl"), cases()).expect("cases");
    let spec = format!(
        r#"name: pets-results
judge: openai/judge-stub
baseline_score: 0.95
rubric:
  threshold: 0.9
  dimensions:
    - {{ key: tool_name, kind: tool_call, weight: 2, floor: 1, check: {{ part: name }} }}
    - {{ key: tool_args, kind: tool_call, weight: 1, check: {{ part: args }} }}
    - {{ key: tool_result, kind: tool_call, weight: 2, floor: 1, check: {{ part: result }} }}
    - {{ key: answer_correct, description: "Does the reply say what the reference says?", weight: 2 }}
targets:
  - {{ label: harness, http: "{base}/eval" }}
cases_file: cases.jsonl
"#
    );
    let spec_path = dir.join("results.yml");
    std::fs::write(&spec_path, spec).expect("write spec");
    let out = Command::new(env!("CARGO_BIN_EXE_lt-runner"))
        .current_dir(&dir)
        .env_remove("LIGHTTRACK_KEY")
        .env_remove("LIGHTTRACK_HTTP_TARGET_SECRET")
        .env("OPENAI_API_KEY", "test-key-not-real")
        .env("LIGHTTRACK_OPENAI_BASE", &base)
        .args([
            "--base",
            &base,
            "bench",
            "--gate",
            "--samples",
            "1",
            "--spec",
        ])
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
    let stderr = String::from_utf8_lossy(&out.stderr).to_string();
    let st = std::mem::take(&mut *state.lock().unwrap());
    (out.status.code().unwrap_or(-1), st, report, stderr)
}

#[test]
fn right_results_pass_and_the_judge_reads_answers_not_documents() {
    let (code, st, _report, stderr) = run(false);
    assert_eq!(code, 0, "right results pass (with a caveat): {stderr}");
    assert_eq!(st.evals.len(), 10, "one /eval request per case");
    // The harness is sent the reference (the target contract) and must ignore it itself.
    assert!(st.evals.iter().any(|e| e["expected"].is_string()));
    let run = st.runs.last().expect("a run was recorded");
    assert_eq!(run["mean_score"].as_f64(), Some(1.0), "{run}");
    assert_eq!(
        st.prompts.len(),
        10,
        "one judge call per case for answer_correct"
    );
    for p in &st.prompts {
        assert!(
            !p.contains("\"tool_calls\""),
            "the judge saw the transcript: {p}"
        );
        assert!(
            !p.contains("\"calls\""),
            "the judge saw the expectation: {p}"
        );
    }
    assert!(st.prompts.iter().any(|p| p.contains("Pet 7 is Rex.")));
}

#[test]
fn a_wrong_result_regresses_and_an_uncalibrated_judge_makes_it_unverified() {
    let (code, st, report, stderr) = run(true);
    let run = st.runs.last().expect("a run was recorded");
    let mean = run["mean_score"].as_f64().expect("mean");
    assert!(mean < 0.95, "the wrong pet sinks the case: {run}");
    assert_eq!(
        code, 4,
        "a judge-scored rubric's regression is unverified until calibrated: {stderr}"
    );
    assert!(stderr.contains("not trusted"), "{stderr}");
    assert_eq!(report["judge"]["trust"], "unknown", "{report}");
}
