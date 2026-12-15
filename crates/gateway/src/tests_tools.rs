//! The tool contract through the wired router: a request with tools is served whole by a chain whose
//! every target can carry it, and refused before any seat is spent by any other.
//!
//! Whether `anthropic` can carry tools turns on `ANTHROPIC_API_KEY`, so every test here holds the
//! shared environment lock and says which it is.

use axum::http::StatusCode;
use serde_json::{json, Value};

use lighttrack_core::test_env::EnvGuard;
use lighttrack_engine::EngineError;

use crate::failover::tests::Script;
use crate::tests::{app, app_on, ask, post};

const AGENT: &str = r#"
    [routes.agent]
    primary = "anthropic/claude-sonnet-5"
    fallback = ["openai/gpt-5.5"]
    [routes.summarize]
    primary = "anthropic/claude-sonnet-5"
    fallback = ["codex/gpt-5.5"]
"#;

fn keyed() -> EnvGuard {
    let mut env = EnvGuard::lock();
    env.set("ANTHROPIC_API_KEY", "test-key-not-a-secret");
    env
}

fn keyless() -> EnvGuard {
    let mut env = EnvGuard::lock();
    env.remove("ANTHROPIC_API_KEY");
    env
}

fn now_tool() -> Value {
    json!([{ "type": "function", "function": { "name": "now" } }])
}

fn with_tools(model: &str) -> Value {
    let mut req = ask(model);
    req["tools"] = now_tool();
    req
}

fn history(model: &str, extra: Value) -> Value {
    json!({ "model": model, "messages": [{ "role": "user", "content": "time?" }, extra] })
}

fn calling() -> Value {
    json!({ "role": "assistant", "content": null, "tool_calls": [{ "id": "c1", "type": "function",
        "function": { "name": "now", "arguments": "{}" } }] })
}

fn message(body: &Value) -> &str {
    body["error"]["message"].as_str().unwrap_or_default()
}

#[tokio::test]
async fn tools_on_a_cli_route_are_refused_before_any_seat_is_spent() {
    let _env = keyless();
    // The route's primary is a CLI: tools cannot pass through, and the refusal names it.
    let app = app(Script::new(vec![]), false);
    let (status, body, _) = post(&app, with_tools("summarize"), &[]).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["error"]["code"], "unsupported");
    let why = message(&body);
    assert!(why.contains("anthropic/claude-sonnet-5@medium"), "{why}");
    assert!(why.contains("ANTHROPIC_API_KEY"), "{why}");
}

/// A continuation turn replays tool history but carries no `tools` field. It is still a tool
/// request: refused 400 up front, not after the primary (which would answer 200 here) is spent.
#[tokio::test]
async fn tool_history_without_a_tools_field_is_refused_before_dispatch() {
    let _env = keyless();
    let result = json!({ "role": "tool", "tool_call_id": "c1", "content": "12:00" });
    for extra in [calling(), result] {
        let app = app(Script::new(vec![("anthropic", Ok("prose"))]), false);
        let (status, body, _) = post(&app, history("summarize", extra), &[]).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert_eq!(body["error"]["code"], "unsupported");
    }
}

#[tokio::test]
async fn tools_pass_through_an_openai_shaped_target_and_come_back_as_tool_calls() {
    let _env = keyless();
    let app = app(Script::new(vec![("openai", Ok("TOOL:now"))]), false);
    let (status, body, _) = post(&app, with_tools("openai/gpt-5.5"), &[]).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["choices"][0]["finish_reason"], "tool_calls");
    assert_eq!(body["choices"][0]["message"]["content"], Value::Null);
    let calls = &body["choices"][0]["message"]["tool_calls"];
    assert_eq!(calls[0]["function"]["name"], "now");
}

#[tokio::test]
async fn with_a_key_a_claude_route_serves_tools_and_fails_over_with_them() {
    let _env = keyed();
    let served = app_on(
        AGENT,
        Script::new(vec![("anthropic", Ok("TOOL:now"))]),
        false,
    );
    let (status, body, headers) = post(&served, with_tools("agent"), &[]).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["choices"][0]["finish_reason"], "tool_calls");
    assert_eq!(
        headers["x-lighttrack-served-by"],
        "anthropic/claude-sonnet-5"
    );

    let limit = EngineError::RateLimited {
        who: "anthropic".into(),
        retry_after: None,
    };
    let script = vec![("anthropic", Err(limit)), ("openai", Ok("TOOL:now"))];
    let spent = app_on(AGENT, Script::new(script), false);
    let (status, body, _) = post(&spent, with_tools("agent"), &[]).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["lighttrack"]["fell_back"], true);
    assert_eq!(body["choices"][0]["finish_reason"], "tool_calls");
}

/// The key makes the primary capable. It does not make the chain capable.
#[tokio::test]
async fn one_target_that_cannot_carry_the_request_refuses_the_whole_chain() {
    let _env = keyed();
    let refused = |req: Value| async move {
        // No scripted answer: spending any seat would panic.
        let app = app_on(AGENT, Script::new(vec![]), false);
        let (status, body, _) = post(&app, req, &[]).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert_eq!(body["error"]["code"], "unsupported");
        message(&body).to_string()
    };
    let why = refused(with_tools("summarize")).await;
    assert!(why.contains("codex/gpt-5.5"), "{why}");

    // OpenAI could serve both of these; the Anthropic target in the same chain could not.
    let why = refused(history("agent", calling())).await;
    assert!(
        why.contains("anthropic/claude-sonnet-5") && why.contains("same `tools`"),
        "{why}"
    );
    let mut both = with_tools("agent");
    both["response_format"] = json!({ "type": "json_schema",
        "json_schema": { "name": "a", "schema": { "type": "object" } } });
    let why = refused(both).await;
    assert!(why.contains("schema"), "{why}");
}
