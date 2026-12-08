//! What each adapter *stamps* about the schema, read off the real call path against a loopback stub.
//!
//! The label is a claim about the wire, so it is tested at the wire: the stub answers by inspecting
//! the request body the adapter actually sent (a schema present, or not), the way a strict provider
//! would, and the outcome's `schema` is asserted against what that request carried.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;

use lighttrack_core::test_env::EnvGuard;
use lighttrack_engine::{
    generate, generate_deterministic, EngineConfig, GenOutcome, SchemaEnforcement,
};
use serde_json::{json, Value};

/// Answers each request with `respond(request_body)` -> (status, body). Daemon thread.
fn stub(respond: fn(&str) -> (u16, String)) -> String {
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
            let (status, body) = respond(&String::from_utf8_lossy(&buf));
            let resp = format!(
                "HTTP/1.1 {status} STUB\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = sock.write_all(resp.as_bytes());
        }
    });
    base
}

fn schema() -> Value {
    json!({"type":"object","additionalProperties":false,"properties":{"x":{"type":"number"}}})
}

fn anthropic_ok(req: &str) -> (u16, String) {
    if !req.contains("tool_choice") {
        let b = json!({"model":"m","stop_reason":"end_turn","content":[{"type":"text","text":"{}"}],"usage":{"input_tokens":1,"output_tokens":1}});
        return (200, b.to_string());
    }
    let b = json!({"model":"m","stop_reason":"tool_use","content":[{"type":"tool_use","name":"verdict","input":{"x":1}}],"usage":{"input_tokens":1,"output_tokens":1}});
    (200, b.to_string())
}

fn gemini_ok(_: &str) -> (u16, String) {
    let b = json!({"candidates":[{"finishReason":"STOP","content":{"parts":[{"text":"{\"x\":1}"}]}}],"usageMetadata":{"promptTokenCount":1,"candidatesTokenCount":1}});
    (200, b.to_string())
}

/// A strict OpenAI-shaped provider: a `json_schema` response_format is a 400, prose is a 200.
fn openai_rejects_schema(body: &str) -> (u16, String) {
    if body.contains("json_schema") {
        return (
            400,
            json!({"error":{"message":"schema unsupported"}}).to_string(),
        );
    }
    let b = json!({"model":"m","choices":[{"finish_reason":"stop","message":{"content":"{\"x\":1}"}}],"usage":{"prompt_tokens":1,"completion_tokens":1}});
    (200, b.to_string())
}

#[test]
fn anthropic_labels_enforced_when_it_forced_the_tool() {
    let mut env = EnvGuard::lock();
    let base = stub(anthropic_ok);
    env.set("ANTHROPIC_API_KEY", "test-key-not-a-secret")
        .set("LIGHTTRACK_ANTHROPIC_BASE", &base);
    let sc = schema();
    let o: GenOutcome = generate(
        &EngineConfig::default(),
        "anthropic",
        "haiku",
        None,
        "hi",
        Some(&sc),
    )
    .expect("stub answers");
    assert_eq!(o.schema, SchemaEnforcement::Enforced);
    let plain = generate(
        &EngineConfig::default(),
        "anthropic",
        "haiku",
        None,
        "hi",
        None,
    )
    .unwrap();
    assert_eq!(plain.schema, SchemaEnforcement::NotRequested);
}

#[test]
fn gemini_labels_partial_when_the_adapter_stripped_a_clause() {
    let mut env = EnvGuard::lock();
    let base = stub(gemini_ok);
    env.set("GEMINI_API_KEY", "test-key-not-a-secret")
        .set("LIGHTTRACK_GEMINI_BASE", &base);
    let sc = schema();
    let o = generate(
        &EngineConfig::default(),
        "google",
        "g",
        None,
        "hi",
        Some(&sc),
    )
    .unwrap();
    assert_eq!(
        o.schema,
        SchemaEnforcement::Partial,
        "additionalProperties was dropped"
    );
    let clean = json!({"type":"object","properties":{"x":{"type":"number"}}});
    let o = generate(
        &EngineConfig::default(),
        "google",
        "g",
        None,
        "hi",
        Some(&clean),
    )
    .unwrap();
    assert_eq!(
        o.schema,
        SchemaEnforcement::Enforced,
        "nothing was stripped"
    );
}

#[test]
fn the_deterministic_fallback_labels_shed() {
    let mut env = EnvGuard::lock();
    let base = stub(openai_rejects_schema);
    env.set("OPENAI_API_KEY", "test-key-not-a-secret")
        .set("LIGHTTRACK_OPENAI_BASE", &base);
    let sc = schema();
    let o = generate_deterministic(
        &EngineConfig::default(),
        "openai",
        "m",
        None,
        "hi",
        Some(&sc),
    )
    .expect("the schema-less retry succeeds");
    assert_eq!(o.schema, SchemaEnforcement::Shed);
    let o =
        generate_deterministic(&EngineConfig::default(), "openai", "m", None, "hi", None).unwrap();
    assert_eq!(
        o.schema,
        SchemaEnforcement::NotRequested,
        "no schema, nothing shed"
    );
}

#[test]
fn the_weakest_fold_orders_shed_partial_enforced() {
    use SchemaEnforcement::*;
    assert_eq!(Enforced.weakest(Partial), Partial);
    assert_eq!(Partial.weakest(Shed), Shed);
    assert_eq!(Shed.weakest(Enforced), Shed);
    assert_eq!(NotRequested.weakest(Enforced), Enforced);
    assert_eq!(NotRequested.weakest(NotRequested), NotRequested);
}
