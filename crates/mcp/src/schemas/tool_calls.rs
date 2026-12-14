//! Output shapes for the observed-MCP-tool-call reads (`list_tool_calls`, `get_tool_call_stats`).
//! Permissive like their siblings: a new field on a row never trips a strict client.

use serde_json::{json, Value};

/// One `tool_calls` row. `arguments` / `result` are present only when the server opted into capture,
/// and arrive already redacted by the project's policy.
pub(super) fn tool_call() -> Value {
    json!({
        "type": "object",
        "additionalProperties": true,
        "required": ["id", "ts", "server", "tool", "status"],
        "properties": {
            "id": {"type":"string"}, "project_id": {"type":"string"}, "ts": {"type":"string"},
            "trace_id": {"type":["string","null"]}, "span_id": {"type":["string","null"]},
            "parent_span_id": {"type":["string","null"]},
            "latency_ms": {"type":["integer","null"]}, "server": {"type":"string"},
            "tool": {"type":"string"}, "status": {"type":"string", "enum": ["success","error"]},
            "error_type": {"type":["string","null"]}, "source": {"type":"string"}
        }
    })
}

/// One per-tool aggregate row.
pub(super) fn tool_call_stats() -> Value {
    json!({
        "type": "object",
        "additionalProperties": true,
        "required": ["server", "tool", "calls", "errors", "error_rate"],
        "properties": {
            "server": {"type":"string"}, "tool": {"type":"string"},
            "calls": {"type":"integer"}, "errors": {"type":"integer"},
            "error_rate": {"type":"number"},
            "p50_ms": {"type":["integer","null"]}, "p95_ms": {"type":["integer","null"]},
            "last_seen": {"type":"string"}
        }
    })
}
