//! JSON-RPC 2.0 framing over stdio. stdout carries protocol bytes only; diagnostics go to stderr.

use std::io::Write;

use serde_json::{json, Value};

/// JSON-RPC 2.0 reserved error codes this server raises.
pub(crate) const PARSE_ERROR: i64 = -32700;
pub(crate) const INVALID_REQUEST: i64 = -32600;
pub(crate) const METHOD_NOT_FOUND: i64 = -32601;
pub(crate) const INVALID_PARAMS: i64 = -32602;

/// A protocol-level fault: the caller's request was malformed, as opposed to a tool that ran and
/// failed (which is an in-band `isError` result the agent can read).
pub(crate) type ProtocolError = (i64, String);

/// MCP revisions this server's behaviour is written against, newest first. `structuredContent` and
/// `outputSchema` are 2025-06-18 features; the older two are accepted because a client that only
/// speaks them still gets the text `content`, which every revision defines.
pub(crate) const SUPPORTED_PROTOCOL_VERSIONS: [&str; 3] =
    ["2025-06-18", "2025-03-26", "2024-11-05"];

/// Version negotiation per the MCP lifecycle: answer with the client's version when it is one we
/// support, otherwise with our newest, and let the client decide whether it can speak that.
/// Echoing an arbitrary string would claim a revision this server has never been checked against.
fn negotiate_version(requested: Option<&str>) -> &'static str {
    requested
        .and_then(|r| SUPPORTED_PROTOCOL_VERSIONS.iter().find(|v| **v == r))
        .copied()
        .unwrap_or(SUPPORTED_PROTOCOL_VERSIONS[0])
}

pub(crate) fn initialize_result(params: &Value) -> Value {
    let pv = negotiate_version(params.get("protocolVersion").and_then(Value::as_str));
    json!({
        "protocolVersion": pv,
        "capabilities": { "tools": {}, "prompts": {}, "resources": {} },
        "serverInfo": { "name": "lighttrack-mcp", "version": env!("CARGO_PKG_VERSION") }
    })
}

/// Wrap text as an MCP tool-call result (`content` + `isError`).
pub(crate) fn tool_text(text: &str, is_error: bool) -> Value {
    json!({ "content": [ { "type": "text", "text": text } ], "isError": is_error })
}

/// A rendered tool result: human-facing Markdown in `content` (what Claude Code shows + relays),
/// plus the exact raw object in `structuredContent` (arrays wrapped under `items`) for clients/agents
/// that consume structure. The Markdown carries full ids so follow-up calls work even where a client
/// drops `structuredContent`.
///
/// When `next_cursor` is set (a paged list with more rows remaining) it is surfaced both ways: in
/// `structuredContent.next_cursor` for structured clients, and as a trailing "More results available"
/// line on the Markdown so an agent reading only the text still knows to page.
pub(crate) fn tool_rendered(markdown: &str, raw: &Value, next_cursor: Option<&str>) -> Value {
    let mut structured = if raw.is_array() {
        json!({ "items": raw })
    } else {
        raw.clone()
    };
    let text = match next_cursor {
        Some(c) => {
            if let Some(obj) = structured.as_object_mut() {
                obj.insert("next_cursor".to_string(), Value::String(c.to_string()));
            }
            format!("{markdown}{}", more_results_line(c))
        }
        None => markdown.to_string(),
    };
    json!({
        "content": [ { "type": "text", "text": text } ],
        "structuredContent": structured,
        "isError": false
    })
}

/// The trailing pagination hint appended to a paged tool's Markdown output.
pub(crate) fn more_results_line(cursor: &str) -> String {
    format!(
        "\n\n_More results available — call again with `cursor={cursor}` to fetch the next page._"
    )
}

pub(crate) fn send_result(out: &mut impl Write, id: Option<Value>, result: Value) {
    send(
        out,
        json!({ "jsonrpc": "2.0", "id": id.unwrap_or(Value::Null), "result": result }),
    );
}

pub(crate) fn send_error(out: &mut impl Write, id: Option<Value>, code: i64, message: &str) {
    send(
        out,
        json!({ "jsonrpc": "2.0", "id": id.unwrap_or(Value::Null), "error": { "code": code, "message": message } }),
    );
}

fn send(out: &mut impl Write, msg: Value) {
    if writeln!(out, "{msg}").and_then(|_| out.flush()).is_err() {
        eprintln!("failed to write response");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn protocol_version_is_negotiated_not_echoed() {
        for v in SUPPORTED_PROTOCOL_VERSIONS {
            let r = initialize_result(&json!({ "protocolVersion": v }));
            assert_eq!(r["protocolVersion"], v);
        }
        let newest = SUPPORTED_PROTOCOL_VERSIONS[0];
        for unknown in [
            json!({ "protocolVersion": "1999-01-01" }),
            json!({}),
            json!(null),
        ] {
            assert_eq!(initialize_result(&unknown)["protocolVersion"], newest);
        }
    }

    #[test]
    fn tool_rendered_without_cursor_is_unchanged() {
        let raw = json!([{ "id": "e1" }]);
        let out = tool_rendered("# table", &raw, None);
        assert_eq!(out["content"][0]["text"], "# table");
        assert_eq!(out["structuredContent"]["items"], raw);
        assert!(out["structuredContent"].get("next_cursor").is_none());
    }

    #[test]
    fn tool_rendered_surfaces_cursor_both_ways() {
        let raw = json!([{ "id": "e1" }]);
        let out = tool_rendered("# table", &raw, Some("deadbeef"));
        assert_eq!(out["structuredContent"]["next_cursor"], "deadbeef");
        let text = out["content"][0]["text"].as_str().unwrap();
        assert!(text.starts_with("# table"));
        assert!(text.contains("cursor=deadbeef"));
        assert!(text.contains("More results available"));
    }
}
