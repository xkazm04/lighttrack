//! Caller tools over the real Anthropic call path, against a mock Messages API on a loopback port.
//! Nothing here reaches api.anthropic.com: the assertions are on the request bodies the mock
//! received, and on what its answers become.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

use lighttrack_core::test_env::EnvGuard;
use lighttrack_core::{ToolCatalog, ToolServer};
use lighttrack_engine::{
    generate, generate_candidate_with_tools, generate_chat, ChatRequest, ChatRole, ChatTurn,
    EngineConfig, EngineError,
};
use serde_json::{json, Value};

type Seen = Arc<Mutex<Vec<Value>>>;

/// Answer every request with `respond(body)`, recording the bodies.
fn mock(respond: fn(&Value) -> (u16, Value)) -> (String, Seen) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let base = format!("http://{}", listener.local_addr().expect("addr"));
    let seen = Seen::default();
    let log = seen.clone();
    std::thread::spawn(move || {
        for mut sock in listener.incoming().flatten() {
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
            log.lock().expect("log").push(body);
            let out = out.to_string();
            let _ = write!(
                sock,
                "HTTP/1.1 {status} MOCK\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\
                 connection: close\r\n\r\n{out}",
                out.len()
            );
        }
    });
    (base, seen)
}

fn keyed(base: &str) -> EnvGuard {
    let mut env = EnvGuard::lock();
    env.set("ANTHROPIC_API_KEY", "test-key-not-a-secret")
        .set("LIGHTTRACK_ANTHROPIC_BASE", base);
    env
}

fn answer(stop: &str, content: Value) -> (u16, Value) {
    let usage = json!({ "input_tokens": 30, "output_tokens": 9 });
    (
        200,
        json!({ "model": "claude-haiku-4-5", "stop_reason": stop, "content": content, "usage": usage }),
    )
}

fn calls_find(_: &Value) -> (u16, Value) {
    let input = json!({ "status": "sold" });
    answer(
        "tool_use",
        json!([{ "type": "tool_use", "id": "toolu_1", "name": "pets_find", "input": input }]),
    )
}

fn catalog() -> ToolCatalog {
    let list = json!({ "tools": [{
        "name": "pets_find", "description": "Find pets by status.",
        "inputSchema": { "type": "object", "properties": { "status": { "type": "string" } } },
    }] });
    ToolCatalog::from_tools_list(&list, ToolServer::default()).expect("catalog")
}

fn candidate(provider: &str, pin: bool) -> lighttrack_engine::Result<String> {
    let cfg = EngineConfig::default();
    let sys = Some("Use the tools.");
    generate_candidate_with_tools(
        &cfg,
        provider,
        "claude-haiku-4-5",
        sys,
        "Which pets are sold?",
        &catalog(),
        pin,
    )
    .map(|g| g.output)
}

#[test]
fn a_candidate_with_tools_reaches_the_messages_api_in_its_own_shape() {
    let (base, seen) = mock(calls_find);
    let _env = keyed(&base);
    let text = candidate("anthropic", true).unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&text).unwrap(),
        json!({ "tool_calls": [{ "name": "pets_find", "arguments": { "status": "sold" } }] }),
        "the scorer reads the same document it reads for every provider"
    );
    let sent = &seen.lock().unwrap()[0];
    assert_eq!(
        sent["tools"],
        json!([{ "name": "pets_find", "description": "Find pets by status.",
            "input_schema": { "type": "object", "properties": { "status": { "type": "string" } } } }])
    );
    assert_eq!(sent["tool_choice"], json!({ "type": "auto" }));
    assert_eq!(sent["system"], "Use the tools.");
    assert_eq!(
        sent["max_tokens"], 16_384,
        "a candidate's ceiling, not a verdict's"
    );
    assert_eq!(sent["temperature"], 0.0);
}

/// A model that takes no sampling parameter answers 400; the retry must still carry the tools.
#[test]
fn dropping_the_temperature_keeps_the_tools() {
    let (base, seen) = mock(|b| match b.get("temperature") {
        Some(_) => (
            400,
            json!({ "error": { "message": "temperature is not supported" } }),
        ),
        None => calls_find(b),
    });
    let _env = keyed(&base);
    assert!(candidate("anthropic", true).unwrap().contains("pets_find"));
    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 2);
    assert_eq!(seen[0]["tools"], seen[1]["tools"]);
}

#[test]
fn an_answer_in_prose_is_a_call_to_nothing() {
    let (base, _) = mock(|_| {
        answer(
            "end_turn",
            json!([{ "type": "text", "text": "No tool fits." }]),
        )
    });
    let _env = keyed(&base);
    let v: Value = serde_json::from_str(&candidate("anthropic", false).unwrap()).unwrap();
    assert_eq!(v, json!({ "tool_calls": [], "content": "No tool fits." }));
}

/// The gateway's path: a whole tool loop, replayed in the OpenAI shape it was recorded in.
#[test]
fn a_replayed_tool_loop_reaches_the_api_as_blocks_and_its_answer_comes_back() {
    let (base, seen) = mock(|_| {
        answer(
            "end_turn",
            json!([{ "type": "text", "text": "Two are sold." }]),
        )
    });
    let _env = keyed(&base);
    let call = json!([{ "id": "call_9", "type": "function",
        "function": { "name": "pets_find", "arguments": "{\"status\":\"sold\"}" } }]);
    let req = ChatRequest {
        turns: vec![
            ChatTurn::user("Which pets are sold?"),
            ChatTurn {
                tool_calls: Some(call),
                ..ChatTurn::assistant("")
            },
            ChatTurn {
                role: ChatRole::Tool,
                tool_call_id: Some("call_9".into()),
                ..ChatTurn::user("rex, tom")
            },
        ],
        tools: Some(catalog().openai_tools()),
        ..Default::default()
    };
    let cfg = EngineConfig::default();
    let out = generate_chat(&cfg, "anthropic", "claude-haiku-4-5", &req).unwrap();
    assert_eq!(out.gen.output, "Two are sold.");
    assert_eq!(out.finish_reason.as_deref(), Some("stop"));
    assert!(out.tool_calls.is_none());
    let sent = &seen.lock().unwrap()[0];
    let input = json!({ "status": "sold" });
    assert_eq!(
        sent["messages"],
        json!([
            { "role": "user", "content": "Which pets are sold?" },
            { "role": "assistant", "content": [
                { "type": "tool_use", "id": "call_9", "name": "pets_find", "input": input }] },
            { "role": "user", "content": [
                { "type": "tool_result", "tool_use_id": "call_9", "content": "rex, tom" }] },
        ])
    );
}

/// A forced choice the model rejects is the caller's answer. Retrying with `auto` would turn "must
/// call" into "may call" without saying so.
#[test]
fn a_rejected_forced_choice_is_reported_and_never_softened() {
    let (base, seen) = mock(|_| {
        let why = "tool_choice: type \"tool\" and \"any\" are not supported for this model.";
        (400, json!({ "type": "error", "error": { "message": why } }))
    });
    let _env = keyed(&base);
    let req = ChatRequest {
        turns: vec![ChatTurn::user("go")],
        tools: Some(catalog().openai_tools()),
        tool_choice: Some(json!("required")),
        ..Default::default()
    };
    let cfg = EngineConfig::default();
    let e = generate_chat(&cfg, "anthropic", "claude-opus-5-5", &req).unwrap_err();
    assert!(
        e.to_string().contains("not supported for this model"),
        "{e}"
    );
    let seen = seen.lock().unwrap();
    assert!(seen
        .iter()
        .all(|b| b["tool_choice"] == json!({ "type": "any" })));
}

#[test]
fn without_a_key_nothing_is_sent_and_the_refusal_names_it() {
    let (base, seen) = mock(calls_find);
    let mut env = keyed(&base);
    env.remove("ANTHROPIC_API_KEY");
    let e = candidate("anthropic", false).unwrap_err();
    assert!(matches!(e, EngineError::Refused { .. }), "{e}");
    assert!(e.to_string().contains("ANTHROPIC_API_KEY"), "{e}");
    assert!(seen.lock().unwrap().is_empty());
}

/// The judge's request, whole: tool translation must not have touched it.
#[test]
fn a_verdict_is_still_one_forced_tool_call_and_never_reads_as_the_callers() {
    let (base, seen) = mock(|_| {
        let verdict = json!({ "score": 1 });
        answer(
            "tool_use",
            json!([{ "type": "tool_use", "id": "t", "name": "verdict", "input": verdict }]),
        )
    });
    let _env = keyed(&base);
    let schema = json!({ "type": "object", "properties": { "score": { "type": "number" } } });
    let cfg = EngineConfig::default();
    let out = generate(&cfg, "anthropic", "haiku", Some("s"), "hi", Some(&schema)).unwrap();
    assert_eq!(out.output, "{\"score\":1}");
    assert_eq!(
        seen.lock().unwrap()[0],
        json!({
            "model": "claude-haiku-4-5", "max_tokens": 4096, "system": "s",
            "messages": [{ "role": "user", "content": "hi" }],
            "tools": [{ "name": "verdict", "description": "Return the evaluation verdict.",
                "input_schema": schema }],
            "tool_choice": { "type": "tool", "name": "verdict" },
        })
    );
}
