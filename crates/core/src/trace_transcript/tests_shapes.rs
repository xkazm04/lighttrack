//! The provider shapes, and that nothing a payload says is dropped because its shape is unknown.

use super::*;
use serde_json::{json, Value};

fn text_of(input: Value, output: Value) -> String {
    let e: LlmEvent = serde_json::from_value(json!({
        "id": "a", "trace_id": "t", "model": "m", "ts": "2026-01-01T00:00:00Z",
        "input": input, "output": output,
    }))
    .expect("event");
    let t = Trace::from_events(vec![e]).expect("trace");
    transcript(&t, &TranscriptOptions::default()).text
}

fn has(text: &str, lines: &[&str]) {
    for l in lines {
        assert!(text.contains(l), "missing {l:?} in\n{text}");
    }
}

#[test]
fn openai_request_and_response() {
    let t = text_of(
        json!({ "model": "secret-model", "temperature": 0.2, "tools": [{ "type": "function", "function": { "name": "search" } }],
            "messages": [
                { "role": "developer", "content": "be brief" },
                { "role": "user", "content": [{ "type": "text", "text": "find it" }, { "type": "image_url", "image_url": { "url": "https://x/y.png" } }] },
                { "role": "assistant", "content": null, "tool_calls": [{ "id": "c1", "type": "function", "function": { "name": "search", "arguments": "{\"q\": \"it\"}" } }] },
                { "role": "tool", "tool_call_id": "c1", "content": "2 hits" }] }),
        json!({ "id": "r", "object": "chat.completion", "usage": { "total_tokens": 9 },
            "choices": [{ "index": 0, "finish_reason": "length", "message": { "role": "assistant", "content": "found", "refusal": null } }] }),
    );
    has(
        &t,
        &[
            "system: be brief",
            "user: find it",
            "https://x/y.png",
            "assistant calls search({\"q\":\"it\"})",
            "tool result (search): 2 hits",
            "assistant: found",
            "finish_reason: \"length\"",
            "input, as stored: tools: ",
        ],
    );
    // The judge is told to ignore which model answered, so it is not told which one did.
    assert!(
        !t.contains("secret-model") && !t.contains("total_tokens"),
        "{t}"
    );
}

#[test]
fn openai_responses_items() {
    let t = text_of(
        json!({ "instructions": "be brief", "input": "find it" }),
        json!({ "object": "response", "output": [
            { "type": "function_call", "id": "fc", "call_id": "c1", "name": "search", "arguments": "{\"q\":1}", "status": "completed" },
            { "type": "function_call_output", "call_id": "c1", "output": "2 hits" },
            { "type": "message", "role": "assistant", "content": [{ "type": "output_text", "text": "found", "annotations": [] }] }] }),
    );
    has(
        &t,
        &[
            "system: be brief",
            "user: find it",
            "assistant calls search({\"q\":1})",
            "tool result (search): 2 hits",
            "assistant: found",
        ],
    );
}

#[test]
fn anthropic_blocks() {
    let t = text_of(
        json!({ "system": [{ "type": "text", "text": "be brief" }], "messages": [
            { "role": "user", "content": "find it" },
            { "role": "assistant", "content": [{ "type": "thinking", "thinking": "hm", "signature": "s" }, { "type": "tool_use", "id": "u1", "name": "search", "input": { "q": "it" } }] },
            { "role": "user", "content": [{ "type": "tool_result", "tool_use_id": "u1", "is_error": true, "content": [{ "type": "text", "text": "no index" }] }] }] }),
        json!({ "type": "message", "role": "assistant", "content": [{ "type": "text", "text": "cannot" }], "stop_reason": "end_turn" }),
    );
    has(
        &t,
        &[
            "system: be brief",
            "assistant thinking: hm",
            "assistant calls search({\"q\":\"it\"})",
            "tool result (search): no index",
            "tool, as stored: is_error: true",
            "assistant: cannot",
        ],
    );
    assert!(!t.contains("end_turn"));
}

#[test]
fn gemini_contents() {
    let t = text_of(
        json!({ "systemInstruction": { "parts": [{ "text": "be brief" }] }, "contents": [
            { "role": "user", "parts": [{ "text": "find it" }] },
            { "role": "model", "parts": [{ "functionCall": { "name": "search", "args": { "q": "it" } } }] },
            { "role": "user", "parts": [{ "functionResponse": { "name": "search", "response": { "hits": 2 } } }] }] }),
        json!({ "candidates": [{ "content": { "role": "model", "parts": [{ "text": "found" }] }, "finishReason": "STOP" }] }),
    );
    has(
        &t,
        &[
            "system: be brief",
            "user: find it",
            "assistant calls search({\"q\":\"it\"})",
            "tool result (search): {\"hits\":2}",
            "assistant: found",
        ],
    );
}

/// OpenTelemetry attributes are strings, so a conversation arrives as JSON inside one.
#[test]
fn a_conversation_logged_as_a_json_string_is_read() {
    let input = json!([{ "role": "user", "parts": [{ "type": "text", "content": "find it" }] },
        { "role": "assistant", "parts": [{ "type": "tool_call", "id": "c", "name": "search", "arguments": { "q": 1 } }] },
        { "role": "tool", "parts": [{ "type": "tool_call_response", "id": "c", "result": "2 hits" }] }]);
    let t = text_of(json!(input.to_string()), json!("found"));
    has(
        &t,
        &[
            "user: find it",
            "assistant calls search({\"q\":1})",
            "2 hits",
            "assistant: found",
        ],
    );
    // A JSON answer that is not a conversation is the answer, as written.
    let t = text_of(json!("q"), json!("{\"total\":  3}"));
    has(&t, &["assistant: {\"total\":  3}"]);
}

/// Every string anywhere in an unfamiliar payload is still in the transcript.
#[test]
fn unknown_shapes_lose_no_text() {
    let shapes = [
        json!({ "question": "alpha", "nested": { "deep": ["beta", { "x": "gamma" }] } }),
        json!(["alpha", "beta", "gamma"]),
        json!([["alpha"], { "k": "beta" }, "gamma"]),
        json!({ "messages": ["alpha", { "role": "user", "content": { "odd": "beta" } }, { "who": "gamma" }] }),
        json!([{ "role": "user", "content": "alpha", "note": "beta" }, { "type": "video", "caption": "gamma" }]),
        json!({ "choices": ["alpha", "beta"], "question": "gamma" }),
        json!({ "messages": [{ "role": "user", "content": "alpha" }], "context": { "page": "beta" }, "mode": "gamma" }),
        json!({ "role": "tool", "content": [{ "type": "text", "text": "alpha" }, { "type": "resource", "uri": "beta" }], "extra": "gamma" }),
        json!({ "type": "function_call", "name": "alpha", "arguments": "beta not json", "why": "gamma" }),
        json!({ "parts": [{ "text": "alpha" }, { "inlineData": { "mimeType": "beta" } }, { "executableCode": { "code": "gamma" } }] }),
        json!({ "content": [{ "type": "text", "text": "alpha", "citations": ["beta"] }], "meta": "gamma" }),
        json!({ "contents": [{ "role": "user", "parts": [{ "text": "alpha" }] }], "safety": "beta", "candidates": "gamma" }),
    ];
    for s in &shapes {
        for (i, o) in [(s.clone(), Value::Null), (Value::Null, s.clone())] {
            let t = text_of(i, o);
            has(&t, &["alpha", "beta", "gamma"]);
        }
    }
    has(
        &text_of(json!(7), json!(false)),
        &["input, as stored: 7", "output, as stored: false"],
    );
}

/// An image would take the whole limit from the conversation; two images are still two values.
#[test]
fn binary_data_is_named_by_size_and_fingerprint() {
    let image = |c: &str| {
        text_of(
            json!([{ "role": "user", "content": [{ "type": "image", "source": { "data": c.repeat(5_000) } }] }]),
            json!("a cat"),
        )
    };
    let (a, b) = (image("QUJD"), image("REVG"));
    has(&a, &["20000 characters of binary data"]);
    assert!(a.len() < 400);
    assert_ne!(a, b);
}
