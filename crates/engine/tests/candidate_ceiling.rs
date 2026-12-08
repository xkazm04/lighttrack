//! The output ceiling each purpose carries, read off the request body the stub actually received.
//!
//! The stub echoes the `max_tokens` it saw back as the completion text, so the assertion is on what
//! reached the wire, not on a constant.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;

use lighttrack_core::test_env::EnvGuard;
use lighttrack_engine::{generate, generate_candidate, EngineConfig, EngineError};
use serde_json::{json, Value};

fn stub(respond: fn(&Value) -> (u16, String)) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let base = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for conn in listener.incoming() {
            let Ok(mut sock) = conn else { continue };
            let mut reader = BufReader::new(sock.try_clone().expect("clone socket"));
            let mut len = 0usize;
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                    break;
                }
                if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    len = v.trim().parse().unwrap_or(0);
                }
            }
            let mut buf = Vec::new();
            let _ = reader.take(len as u64).read_to_end(&mut buf);
            let body: Value = serde_json::from_slice(&buf).unwrap_or(Value::Null);
            let (status, out) = respond(&body);
            let resp = format!(
                "HTTP/1.1 {status} STUB\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{out}",
                out.len()
            );
            let _ = sock.write_all(resp.as_bytes());
        }
    });
    base
}

/// Anthropic: completion text is the `max_tokens` the request carried.
fn anthropic_echo(req: &Value) -> (u16, String) {
    let text = req["max_tokens"].to_string();
    let b = json!({"model":"m","stop_reason":"end_turn","content":[{"type":"text","text":text}],"usage":{"input_tokens":1,"output_tokens":1}});
    (200, b.to_string())
}

/// OpenAI: completion text is the `max_completion_tokens` it carried (or "none").
fn openai_echo(req: &Value) -> (u16, String) {
    let text = req
        .get("max_completion_tokens")
        .map_or("none".to_string(), |v| v.to_string());
    let b = json!({"model":"m","choices":[{"finish_reason":"stop","message":{"content":text}}],"usage":{"prompt_tokens":1,"completion_tokens":1}});
    (200, b.to_string())
}

fn anthropic_env(env: &mut EnvGuard, base: &str) {
    env.set("ANTHROPIC_API_KEY", "test-key-not-a-secret")
        .set("LIGHTTRACK_ANTHROPIC_BASE", base);
}

/// A judge verdict keeps its 4096 ceiling; a candidate on the same path gets the larger one.
#[test]
fn a_candidate_carries_a_larger_ceiling_than_a_judge_verdict() {
    let mut env = EnvGuard::lock();
    anthropic_env(&mut env, &stub(anthropic_echo));
    let cfg = EngineConfig::default();
    let judge = generate(&cfg, "anthropic", "haiku", None, "hi", None).unwrap();
    assert_eq!(judge.output, "4096");
    let cand = generate_candidate(&cfg, "anthropic", "haiku", None, "hi", None, false).unwrap();
    assert_eq!(cand.output, "16384");
    let pinned = generate_candidate(&cfg, "anthropic", "haiku", None, "hi", None, true).unwrap();
    assert_eq!(
        pinned.output, "16384",
        "pinning does not change the ceiling"
    );
}

/// Candidate generation never sends a ceiling the other adapters did not already have.
#[test]
fn a_candidate_on_an_openai_shaped_provider_sends_no_ceiling() {
    let mut env = EnvGuard::lock();
    let base = stub(openai_echo);
    env.set("OPENAI_API_KEY", "test-key-not-a-secret")
        .set("LIGHTTRACK_OPENAI_BASE", &base);
    let cand = generate_candidate(
        &EngineConfig::default(),
        "openai",
        "m",
        None,
        "hi",
        None,
        true,
    )
    .unwrap();
    assert_eq!(cand.output, "none");
}

/// **Truncated stays truthful.** A cut-off candidate is an error naming the cap, and the stub sees
/// exactly one request: nothing re-runs it with a bigger ceiling.
#[test]
fn a_truncated_candidate_is_an_error_and_is_not_retried() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static HITS: AtomicUsize = AtomicUsize::new(0);
    fn cut_off(_: &Value) -> (u16, String) {
        HITS.fetch_add(1, Ordering::SeqCst);
        let b = json!({"model":"m","stop_reason":"max_tokens","content":[{"type":"text","text":"par"}],"usage":{"input_tokens":1,"output_tokens":16384}});
        (200, b.to_string())
    }
    let mut env = EnvGuard::lock();
    anthropic_env(&mut env, &stub(cut_off));
    let err = generate_candidate(
        &EngineConfig::default(),
        "anthropic",
        "haiku",
        None,
        "hi",
        None,
        true,
    )
    .expect_err("a cut-off body is never a completion");
    assert!(
        matches!(err, EngineError::Truncated { cap: 16384, .. }),
        "got {err:?}"
    );
    assert_eq!(HITS.load(Ordering::SeqCst), 1);
}
