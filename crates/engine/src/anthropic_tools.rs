//! Caller tools on the Anthropic Messages API: the engine's OpenAI-shaped vocabulary translated onto
//! Anthropic's wire, and the answer translated back.
//!
//! The two shapes carry the same things differently. A tool result is a `user` message here, and all
//! the results of one assistant turn go in **one** message, before any text; call arguments are an
//! object, not JSON text. What has no counterpart is an error before the request, never a silent drop.

use serde_json::{json, Map, Value};

use crate::chat::{ChatRole, ChatTurn};
use crate::{EngineError, Result};

fn refuse<T>(why: String) -> Result<T> {
    Err(EngineError::Other(format!("anthropic tools: {why}")))
}

/// The `tools` array: each `{type: function, function: {…}}` as `{name, description, input_schema}`.
pub(crate) fn tools(openai: &Value) -> Result<Value> {
    let defs = openai.as_array().map(Vec::as_slice).unwrap_or_default();
    let out: Result<Vec<Value>> = defs.iter().map(tool).collect();
    out.map(Value::Array)
}

fn tool(def: &Value) -> Result<Value> {
    let f = match (def["type"].as_str(), def.get("function")) {
        (Some("function"), Some(f)) => f,
        (kind, _) => {
            return refuse(format!(
                "a tool of type '{}' cannot be translated; only function tools can",
                kind.unwrap_or("?")
            ))
        }
    };
    let Some(name) = f["name"].as_str().filter(|n| !n.is_empty()) else {
        return refuse("a function tool has no name".into());
    };
    let mut schema = match f.get("parameters") {
        None | Some(Value::Null) => Map::new(),
        Some(Value::Object(o)) => o.clone(),
        Some(_) => {
            return refuse(format!(
                "the parameters of '{name}' are not a JSON Schema object"
            ))
        }
    };
    // A function's parameters are an object by definition; OpenAI lets the schema leave that unsaid
    // and this API does not.
    schema.entry("type").or_insert_with(|| json!("object"));
    let mut out = json!({ "name": name, "input_schema": schema });
    if let Some(d) = f["description"].as_str().filter(|d| !d.is_empty()) {
        out["description"] = json!(d);
    }
    if f["strict"] == json!(true) {
        out["strict"] = json!(true);
    }
    Ok(out)
}

/// `auto`, `none`, `required` (any tool) or one named function.
pub(crate) fn tool_choice(openai: &Value) -> Result<Value> {
    match (openai.as_str(), openai.pointer("/function/name")) {
        (Some("auto"), _) => Ok(json!({ "type": "auto" })),
        (Some("none"), _) => Ok(json!({ "type": "none" })),
        (Some("required"), _) => Ok(json!({ "type": "any" })),
        (None, Some(Value::String(name))) => Ok(json!({ "type": "tool", "name": name })),
        _ => refuse(format!("tool_choice {openai} has no counterpart")),
    }
}

/// The `messages` array. A turn with no tool traffic keeps the plain string content it always had.
pub(crate) fn messages(turns: &[ChatTurn]) -> Result<Vec<Value>> {
    let mut out: Vec<Value> = Vec::with_capacity(turns.len());
    for t in turns {
        let calls = t.tool_calls.as_ref().and_then(Value::as_array);
        match t.role {
            ChatRole::Tool => {
                let block = tool_result(t)?;
                match open_results(&mut out) {
                    Some(blocks) => blocks.push(block),
                    None => out.push(json!({ "role": "user", "content": [block] })),
                }
            }
            ChatRole::User => match open_results(&mut out) {
                // Text beside results goes after them, in the same message.
                Some(_) if t.content.is_empty() => {}
                Some(blocks) => blocks.push(json!({ "type": "text", "text": t.content })),
                None => out.push(json!({ "role": "user", "content": t.content })),
            },
            ChatRole::Assistant => out.push(match calls.filter(|c| !c.is_empty()) {
                Some(calls) => json!({ "role": "assistant", "content": assistant(t, calls)? }),
                None => json!({ "role": "assistant", "content": t.content }),
            }),
        }
    }
    Ok(out)
}

/// The block list of the last message, when it is the one collecting an assistant turn's results.
fn open_results(out: &mut [Value]) -> Option<&mut Vec<Value>> {
    let last = out.last_mut().filter(|m| m["role"] == "user")?;
    last["content"].as_array_mut()
}

fn tool_result(t: &ChatTurn) -> Result<Value> {
    let Some(id) = t.tool_call_id.as_deref() else {
        return refuse("a tool result does not say which call it answers".into());
    };
    let mut block = json!({ "type": "tool_result", "tool_use_id": id });
    if !t.content.is_empty() {
        block["content"] = json!(t.content);
    }
    Ok(block)
}

fn assistant(t: &ChatTurn, calls: &[Value]) -> Result<Vec<Value>> {
    let text = (!t.content.is_empty()).then(|| Ok(json!({ "type": "text", "text": t.content })));
    text.into_iter().chain(calls.iter().map(tool_use)).collect()
}

fn tool_use(call: &Value) -> Result<Value> {
    let f = &call["function"];
    let (Some(id), Some(name)) = (call["id"].as_str(), f["name"].as_str()) else {
        return refuse("a replayed tool call has no id or no function name".into());
    };
    let input = match &f["arguments"] {
        Value::Null => Some(json!({})),
        Value::String(s) if s.trim().is_empty() => Some(json!({})),
        Value::String(s) => serde_json::from_str(s).ok(),
        other => Some(other.clone()),
    };
    match input.filter(Value::is_object) {
        Some(input) => Ok(json!({ "type": "tool_use", "id": id, "name": name, "input": input })),
        None => refuse(format!(
            "the arguments of call '{id}' to '{name}' are not a JSON object"
        )),
    }
}

/// The calls an answer asks for, in the shape the callers of every other provider read; `None` when
/// it asks for none.
pub(crate) fn tool_calls(resp: &Value) -> Option<Value> {
    let blocks = resp["content"].as_array()?;
    let calls: Vec<Value> = blocks
        .iter()
        .filter(|b| b["type"] == "tool_use")
        .map(|b| {
            json!({ "id": b["id"], "type": "function",
                "function": { "name": b["name"], "arguments": b["input"].to_string() } })
        })
        .collect();
    (!calls.is_empty()).then_some(Value::Array(calls))
}

/// `stop_reason` in the OpenAI vocabulary. One this mapping does not know passes through as it is.
pub(crate) fn finish_reason(resp: &Value) -> Option<String> {
    let reason = match resp["stop_reason"].as_str()? {
        "end_turn" | "stop_sequence" => "stop",
        "tool_use" => "tool_calls",
        "refusal" => "content_filter",
        other => other,
    };
    Some(reason.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn turn(role: ChatRole, content: &str) -> ChatTurn {
        ChatTurn {
            role,
            ..ChatTurn::user(content)
        }
    }

    fn result(id: &str, content: &str) -> ChatTurn {
        ChatTurn {
            tool_call_id: Some(id.into()),
            ..turn(ChatRole::Tool, content)
        }
    }

    fn calling(content: &str, calls: Value) -> ChatTurn {
        ChatTurn {
            tool_calls: Some(calls),
            ..turn(ChatRole::Assistant, content)
        }
    }

    fn call(id: &str, arguments: &str) -> Value {
        json!({ "id": id, "type": "function",
            "function": { "name": "now", "arguments": arguments } })
    }

    #[test]
    fn a_function_becomes_a_tool_with_an_object_schema() {
        let schema = json!({ "type": "object", "properties": { "tz": { "type": "string" } } });
        let out = tools(&json!([
            { "type": "function", "function": { "name": "now", "description": "The time.",
                "parameters": schema, "strict": true } },
            { "type": "function", "function": { "name": "ping", "parameters": null } },
        ]))
        .unwrap();
        assert_eq!(
            out,
            json!([
                { "name": "now", "description": "The time.", "input_schema": schema, "strict": true },
                { "name": "ping", "input_schema": { "type": "object" } },
            ])
        );
        for bad in [
            json!([{ "type": "custom", "custom": { "name": "x" } }]),
            json!([{ "type": "function", "function": {} }]),
            json!([{ "type": "function", "function": { "name": "x", "parameters": [] } }]),
        ] {
            assert!(tools(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn every_tool_choice_maps_or_is_refused() {
        let map = |v: Value| tool_choice(&v).ok();
        assert_eq!(map(json!("auto")), Some(json!({ "type": "auto" })));
        assert_eq!(map(json!("none")), Some(json!({ "type": "none" })));
        assert_eq!(map(json!("required")), Some(json!({ "type": "any" })));
        let named = json!({ "type": "function", "function": { "name": "now" } });
        assert_eq!(map(named), Some(json!({ "type": "tool", "name": "now" })));
        assert_eq!(map(json!("sometimes")), None);
        assert_eq!(map(json!({ "type": "allowed_tools" })), None);
    }

    /// The rule a one-to-one mapping breaks: every result of one assistant turn is in the one message
    /// after it, results first.
    #[test]
    fn parallel_results_share_one_message_and_text_follows_them() {
        let calls = json!([call("c1", r#"{"tz":"UTC"}"#), call("c2", "")]);
        let out = messages(&[
            turn(ChatRole::User, "both times?"),
            calling("Checking.", calls),
            result("c1", "12:00"),
            result("c2", ""),
            turn(ChatRole::User, "thanks, and?"),
        ])
        .unwrap();
        assert_eq!(
            json!(out),
            json!([
                { "role": "user", "content": "both times?" },
                { "role": "assistant", "content": [
                    { "type": "text", "text": "Checking." },
                    { "type": "tool_use", "id": "c1", "name": "now", "input": { "tz": "UTC" } },
                    { "type": "tool_use", "id": "c2", "name": "now", "input": {} },
                ] },
                { "role": "user", "content": [
                    { "type": "tool_result", "tool_use_id": "c1", "content": "12:00" },
                    { "type": "tool_result", "tool_use_id": "c2" },
                    { "type": "text", "text": "thanks, and?" },
                ] },
            ])
        );
    }

    #[test]
    fn each_assistant_turn_gets_its_own_results_message() {
        let round = |id: &str| [calling("", json!([call(id, "{}")])), result(id, "ok")];
        let mut turns = vec![turn(ChatRole::User, "go")];
        turns.extend(round("c1"));
        turns.extend(round("c2"));
        let out = messages(&turns).unwrap();
        let roles: Vec<&str> = out.iter().filter_map(|m| m["role"].as_str()).collect();
        assert_eq!(roles, ["user", "assistant", "user", "assistant", "user"]);
        assert_eq!(out[4]["content"].as_array().map(Vec::len), Some(1));
    }

    #[test]
    fn what_cannot_be_carried_is_refused_by_name() {
        let why = |t: ChatTurn| messages(&[t]).unwrap_err().to_string();
        let broken = why(calling("", json!([call("c1", r#"{"tz":"#)])));
        assert!(broken.contains("'c1' to 'now'"), "{broken}");
        let list = why(calling("", json!([call("c1", "[1]")])));
        assert!(list.contains("not a JSON object"), "{list}");
        let orphan = why(turn(ChatRole::Tool, "12:00"));
        assert!(orphan.contains("which call it answers"), "{orphan}");
    }

    #[test]
    fn an_answer_comes_back_in_the_shape_every_caller_reads() {
        let resp = json!({ "stop_reason": "tool_use", "content": [
            { "type": "thinking", "thinking": "", "signature": "s" },
            { "type": "text", "text": "Looking." },
            { "type": "tool_use", "id": "toolu_1", "name": "now", "input": { "tz": "UTC" } },
            { "type": "tool_use", "id": "toolu_2", "name": "now", "input": {} },
        ] });
        let calls = tool_calls(&resp).unwrap();
        assert_eq!(calls.as_array().map(Vec::len), Some(2));
        assert_eq!(calls[0]["id"], "toolu_1");
        assert_eq!(calls[0]["function"]["arguments"], r#"{"tz":"UTC"}"#);
        assert_eq!(finish_reason(&resp).as_deref(), Some("tool_calls"));
        // ...and that shape is the one a continuation replays.
        let back = messages(&[calling("Looking.", calls)]).unwrap();
        assert_eq!(back[0]["content"][1], resp["content"][2]);

        let prose = json!({ "stop_reason": "end_turn",
            "content": [{ "type": "text", "text": "x" }] });
        assert_eq!(tool_calls(&prose), None);
        assert_eq!(finish_reason(&prose).as_deref(), Some("stop"));
        let declined = json!({ "stop_reason": "refusal", "content": [] });
        assert_eq!(finish_reason(&declined).as_deref(), Some("content_filter"));
    }
}
