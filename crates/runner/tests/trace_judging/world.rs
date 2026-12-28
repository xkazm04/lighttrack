//! The stub world: the LightTrack API, the screening model and the judge in one.

use std::collections::BTreeMap;
use std::process::{Command, Output};
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};

use crate::stub::{self, Log, Request};

#[derive(Default)]
pub struct World {
    /// Trace id to its events.
    pub traces: BTreeMap<String, Vec<Value>>,
    pub scores: BTreeMap<String, Vec<Value>>,
    pub screens: Vec<Value>,
    /// The API predates `/v1/trace-screens`.
    pub old_api: bool,
    /// It has the route and does not know the `trace_id` filter.
    pub ignores_trace_id: bool,
}

pub type Shared = Arc<Mutex<World>>;

pub fn event(trace: &str, n: usize, extra: Value) -> Value {
    let mut v = json!({ "id": format!("{trace}-{n}"), "project_id": "p", "trace_id": trace,
        "model": "app-model", "ts": format!("2026-01-01T00:00:{n:02}Z"), "cost_usd": 0.01 });
    for (k, x) in extra.as_object().expect("object") {
        v[k] = x.clone();
    }
    v
}

/// `n` two-step traces. The first is an error; every trace's words are its own.
pub fn world(n: usize) -> Shared {
    let mut w = World::default();
    for i in 0..n {
        let id = format!("trace-{i:02}");
        let ask = json!([{ "role": "user", "content": format!("ask-{i:02}") }]);
        let more = json!([{ "role": "user", "content": format!("ask-{i:02}") },
            { "role": "assistant", "content": format!("look-{i:02}") },
            { "role": "tool", "content": format!("row-{i:02}") }]);
        let status = if i == 0 { "error" } else { "success" };
        w.traces.insert(
            id.clone(),
            vec![
                event(
                    &id,
                    0,
                    json!({ "input": ask, "output": format!("look-{i:02}") }),
                ),
                event(
                    &id,
                    1,
                    json!({ "input": more, "output": format!("done-{i:02}"), "status": status }),
                ),
            ],
        );
    }
    Arc::new(Mutex::new(w))
}

pub fn query(path: &str, key: &str) -> Option<String> {
    let v = path
        .split_once('?')?
        .1
        .split('&')
        .find_map(|kv| kv.strip_prefix(&format!("{key}=")))?;
    Some(
        v.replace("%2F", "/")
            .replace("%3A", ":")
            .replace("%40", "@"),
    )
}

/// `suspicion` rises with the trace number, so what a model screen admits is known in advance.
pub fn model(body: &Value) -> Value {
    let prompt = body["messages"].to_string();
    let content = if body["model"] == "screen-x" {
        let n = (0..99).find(|i| prompt.contains(&format!("ask-{i:02}")));
        match n {
            Some(3) => "I would rather not say.".to_string(),
            n => json!({ "suspicion": n.unwrap_or(0) as f64 / 100.0, "reason": "step 2" })
                .to_string(),
        }
    } else {
        r#"{"score":1,"max":1,"pass":true,"reasoning":"ok"}"#.to_string()
    };
    json!({ "choices": [{ "message": { "content": content }, "finish_reason": "stop" }],
        "usage": { "prompt_tokens": 1000, "completion_tokens": 100 } })
}

pub fn answer(w: &Shared, r: &Request) -> Option<Value> {
    let mut w = w.lock().expect("world");
    let route = r.path.split('?').next().unwrap_or("");
    let id = route.strip_prefix("/v1/traces/");
    match (r.method.as_str(), route) {
        ("GET", "/v1/prices") => Some(json!([
            { "provider": "openai", "model": "judge-x", "input_per_mtok": 100.0, "output_per_mtok": 0.0 },
            { "provider": "openai", "model": "screen-x", "input_per_mtok": 1.0, "output_per_mtok": 0.0 }])),
        ("POST", "/v1/chat/completions") => Some(model(&r.body)),
        (_, "/v1/trace-screens") if w.old_api => None,
        ("GET", "/v1/trace-screens") => {
            let want = |s: &Value, k: &str| {
 (k == "trace_id" && w.ignores_trace_id) || query(&r.path, k).is_none_or(|v| s[k] == v) };
            let found = w.screens.iter();
            let found = found.filter(|s| want(s, "trace_id") && want(s, "screener"));
            Some(json!({ "screens": found.cloned().collect::<Vec<_>>() }))
        }
        ("POST", "/v1/trace-screens") => {
            for s in r.body.as_array().expect("an array of screens") {
                // What the API refuses, and the whole batch with it.
                for signal in s["signals"].as_array().into_iter().flatten() {
                    assert!((1..=200).contains(&signal.as_str().expect("text").len()));
                }
                let key = |x: &Value| {
                    ["trace_id", "screener", "evidence_digest"].map(|k| x[k].to_string())
                };
                w.screens.retain(|x| key(x) != key(s));
                w.screens.push(s.clone());
            }
            Some(json!({}))
        }
        ("GET", "/v1/traces") => Some(
            w.traces
                .iter()
                .map(|(id, events)| {
                    let failed = events.iter().any(|e| e["status"] == "error");
                    json!({ "trace_id": id, "project_id": "p", "started_at": "2026-01-01T00:00:00Z",
                        "ended_at": "2026-01-01T00:00:01Z", "duration_ms": 1000, "spans": events.len(),
                        "cost_usd": 0.02, "input_tokens": 0, "output_tokens": 0, "total_tokens": 0,
                        "errors": usize::from(failed), "status": if failed { "error" } else { "success" } })
                })
                .collect(),
        ),
        ("POST", _) => {
            let id = id?.strip_suffix("/score")?.to_string();
            let mut s = r.body.clone();
            s["event_id"] = json!(format!("{id}-0"));
            if let Some(e) = r.body.get("evidence") {
                s["detail"]["coverage"] = json!({ "evidence": e });
            }
            w.scores.entry(id).or_default().push(s);
            Some(json!({}))
        }
        ("GET", _) => {
            let id = id?;
            let events = w.traces.get(id)?.iter().cloned();
            let events = events.map(|e| serde_json::from_value(e).expect("event"));
            let trace = lighttrack_core::Trace::from_events(events.collect()).expect("trace");
            let mut v = json!(trace);
            v["scores"] = json!(w.scores.get(id).cloned().unwrap_or_default());
            Some(v)
        }
        _ => None,
    }
}

pub fn serve(w: &Shared) -> (String, Log) {
    let w = w.clone();
    stub::serve(move |r| answer(&w, r))
}

pub fn runner(base: &str, global: &[&str], args: &[&str]) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_lt-runner"));
    c.current_dir(std::env::temp_dir())
        .env_remove("LIGHTTRACK_KEY")
        .env("OPENAI_API_KEY", "test-key-not-real")
        .env("LIGHTTRACK_OPENAI_BASE", base)
        .args(["--base", base, "--model", "openai/judge-x"])
        .args(global)
        .args(["score-traces", "--project", "p", "--rubric", "be right"])
        .args(args);
    c
}

pub fn run(base: &str, args: &[&str]) -> (Output, String) {
    let out = runner(base, &[], args).output().expect("spawn lt-runner");
    let said =
        String::from_utf8_lossy(&out.stdout).to_string() + &String::from_utf8_lossy(&out.stderr);
    (out, said)
}

pub fn calls(log: &Log, model: &str) -> Vec<Request> {
    let log = log.lock().expect("log");
    let to = log.iter().filter(|r| r.body["model"] == model);
    to.cloned().collect()
}

pub fn posts(log: &Log, part: &str) -> usize {
    let log = log.lock().expect("log");
    log.iter()
        .filter(|r| r.method == "POST" && r.path.contains(part))
        .count()
}
