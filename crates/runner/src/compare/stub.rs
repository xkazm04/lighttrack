//! A loopback HTTP stub that plays the LightTrack API and several HTTP-kind targets, for offline
//! end-to-end tests of `run_compare`.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};

pub(crate) type Posts = Arc<Mutex<Vec<(String, Value)>>>;

fn read_request(s: &mut TcpStream) -> Option<(String, String, Vec<u8>)> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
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

/// Lab #1's seat refusal, verbatim: the sentence a ChatGPT login answers for a model it will not serve.
pub(crate) const SEAT_REFUSAL: &str =
    "The 'gpt-5.5' model is not supported when using Codex with a ChatGPT account.";

/// `(status, Retry-After, body)` for one stubbed request. Every call to a target is logged as a
/// `hit <path>` post, so a test can count what was actually dispatched.
fn answer(
    method: &str,
    path: &str,
    body: &[u8],
    posts: &Posts,
) -> (u16, Option<&'static str>, Value) {
    if path.starts_with("/t/") {
        posts
            .lock()
            .unwrap()
            .push((format!("hit {path}"), Value::Null));
    }
    if path == "/t/unsupported" {
        return (400, None, json!({ "detail": SEAT_REFUSAL }));
    }
    if path == "/t/limited" {
        return (429, Some("0"), json!({}));
    }
    if path == "/t/garbled" {
        return (200, None, json!({ "unexpected": true }));
    }
    (200, None, answer_ok(method, path, body, posts))
}

fn answer_ok(method: &str, path: &str, body: &[u8], posts: &Posts) -> Value {
    let body: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
    match (method, path) {
        ("GET", "/v1/rubrics/rub") => json!({
            "id": "rub", "project_id": "p", "name": "hit",
            "dimensions": [{ "key": "hit", "description": "contains the reference", "kind": "contains" }],
        }),
        // One priced judge model, at $1 per token, so any token a test sees spent is a visible dollar.
        ("GET", "/v1/prices") => json!([{
            "provider": "openai", "model": "judge-x", "input_per_mtok": 1_000_000.0,
            "output_per_mtok": 1_000_000.0,
        }]),
        // The benchmark's history is whatever this stub was posted: a second run against the same
        // stub finds the first as its previous comparable run.
        ("GET", "/v1/benchmarks/bid/runs") => Value::Array(
            posts
                .lock()
                .unwrap()
                .iter()
                .filter(|(p, _)| p == "/v1/benchmark-runs")
                .map(|(_, b)| b.clone())
                .collect(),
        ),
        ("GET", _) => json!([]),
        // `strong` answers every case; `weak` only the easy ones — so the tiers separate them.
        ("POST", "/t/strong") | ("POST", "/t/weak") => {
            let input = body["input"].as_str().unwrap_or("");
            let expected = body["expected"].as_str().unwrap_or("");
            let right = path == "/t/strong" || input.contains("easy");
            let cost = if path == "/t/strong" { 0.004 } else { 0.001 };
            json!({
                "output": if right { expected } else { "nope" },
                "cost_usd": cost, "latency_ms": if path == "/t/strong" { 200 } else { 50 },
            })
        }
        // An OpenAI-shaped judge: a verdict, unless the prompt carries the word BAD — then prose
        // that no repair re-ask can parse. 10 + 5 tokens per call either way.
        ("POST", "/v1/chat/completions") => {
            let bad = body.to_string().contains("BAD");
            let content = if bad {
                "I cannot give a verdict."
            } else {
                r#"{"score":1,"max":1,"pass":true,"reasoning":"ok"}"#
            };
            json!({
                "choices": [{ "message": { "content": content }, "finish_reason": "stop" }],
                "usage": { "prompt_tokens": 10, "completion_tokens": 5 },
            })
        }
        ("POST", p) => {
            posts.lock().unwrap().push((p.to_string(), body));
            json!({})
        }
        _ => Value::Null,
    }
}

pub(crate) fn serve(posts: Posts) -> String {
    serve_logged(posts, Arc::default())
}

/// Every request the stub received, as `(method, path)`: the proof a caller made no call at all.
pub(crate) type Requests = Arc<Mutex<Vec<(String, String)>>>;

/// [`serve`], also recording each request in `log`.
pub(crate) fn serve_logged(posts: Posts, log: Requests) -> String {
    serve_routed(posts, log, |_, _, _, _| None)
}

/// Routes a test adds in front of the stub's own: `(method, path, body, posts)` to an answer, or
/// `None` to fall through. A test's domain stays in the test, not in this file.
pub(crate) type Routes = fn(&str, &str, &Value, &Posts) -> Option<Value>;

/// [`serve_logged`] with `routes` consulted first.
pub(crate) fn serve_routed(posts: Posts, log: Requests, routes: Routes) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let base = format!("http://{}", listener.local_addr().expect("addr"));
    std::thread::spawn(move || {
        for conn in listener.incoming().flatten() {
            let (posts, log) = (posts.clone(), log.clone());
            std::thread::spawn(move || {
                let mut conn = conn;
                let Some((m, p, body)) = read_request(&mut conn) else {
                    return;
                };
                log.lock().unwrap().push((m.clone(), p.clone()));
                let parsed: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
                if let Some(out) = routes(&m, &p, &parsed, &posts) {
                    let out = out.to_string();
                    let _ = write!(
                        conn,
                        "HTTP/1.1 200 X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{out}",
                        out.len()
                    );
                    return;
                }
                let (status, retry_after, out) = answer(&m, &p, &body, &posts);
                let out = out.to_string();
                let retry = retry_after.map_or(String::new(), |r| format!("retry-after: {r}\r\n"));
                let _ = write!(
                    conn,
                    "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\n{retry}content-length: {}\r\nconnection: close\r\n\r\n{out}",
                    out.len()
                );
            });
        }
    });
    base
}

// Track residue (M32): appended as one block.
/// What a caller-supplied stub answers with: `(method, path-with-query, body) -> (status, body)`.
pub(crate) type Handler = Arc<dyn Fn(&str, &str, &Value) -> (u16, Value) + Send + Sync>;

/// [`serve`] with the routes supplied by the caller — for a test whose stub plays a part of the
/// API this file's fixed table does not (a traffic replay reads events and stored verdicts).
pub(crate) fn serve_with(handler: Handler) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let base = format!("http://{}", listener.local_addr().expect("addr"));
    std::thread::spawn(move || {
        for conn in listener.incoming().flatten() {
            let handler = handler.clone();
            std::thread::spawn(move || {
                let mut conn = conn;
                let Some((m, p, body)) = read_request(&mut conn) else {
                    return;
                };
                let body: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
                let (status, out) = handler(&m, &p, &body);
                let out = out.to_string();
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
