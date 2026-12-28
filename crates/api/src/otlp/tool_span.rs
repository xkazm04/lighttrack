//! OpenTelemetry **MCP / tool-execution** spans → [`ToolCall`].
//!
//! A span is a tool call when it carries `gen_ai.tool.name` and either `mcp.method.name =
//! "tools/call"` (the MCP semantic conventions, status *Development*) or `gen_ai.operation.name =
//! "execute_tool"` (GenAI). Such a span used to be refused (`not_genai`, or `bad_request` for an
//! `execute_tool` span with no model); it is now a row of its own, never an event, so it touches no
//! cost, usage, limit or rollup. Attribute names are read as lists, newest first, like the GenAI
//! mapper's, because the MCP conventions are still moving:
//!
//! | `ToolCall` field | attributes, in precedence order |
//! |---|---|
//! | `tool` | `gen_ai.tool.name` |
//! | `server` | `service.name` (resource), else `unknown_service` |
//! | `mcp_method` | `mcp.method.name` |
//! | `protocol_version` | `mcp.protocol.version` |
//! | `transport` | `network.transport` |
//! | `error_type` | `error.type` (`tool_error` = the TypeScript SDK's `isError`), `rpc.response.status_code`, `rpc.jsonrpc.error_code` |
//! | `arguments` | `gen_ai.tool.call.arguments`, `mcp.tool.arguments` (opt-in capture) |
//! | `result` | `gen_ai.tool.call.result`, `mcp.tool.result` (opt-in capture) |
//! | `project_id` | `lighttrack.project_id` (resource or span), else `?project=` |
//!
//! A `tools/call` span of kind `CLIENT` is the caller's view of a call the server records itself;
//! it is answered `unmapped` / `mcp_client_span` so one call is never two rows.

use lighttrack_core::time::Timestamp;
use serde_json::{Map, Value};

use lighttrack_core::{new_id, ToolCall, ToolCallStatus};

use super::proto::{EnumValue, FlatSpan};
use super::semconv::{nonempty, start_of};

const ERROR_TYPE_KEYS: &[&str] = &[
    "error.type",
    "rpc.response.status_code",
    "rpc.jsonrpc.error_code",
];
const ARGUMENT_KEYS: &[&str] = &["gen_ai.tool.call.arguments", "mcp.tool.arguments"];
const RESULT_KEYS: &[&str] = &["gen_ai.tool.call.result", "mcp.tool.result"];

/// What the OTLP door should do with a span before trying the GenAI mapping.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum ToolSpan {
    /// Not a tool call: the GenAI mapper decides.
    Not,
    /// The MCP client's span of a `tools/call`: not recorded (the server's span is the row).
    Client,
    /// A tool call to record.
    Call,
}

pub(super) fn classify(fs: &FlatSpan<'_>) -> ToolSpan {
    let text = |k: &str| fs.attr(k).and_then(|v| v.as_str()).map(str::trim);
    if text("gen_ai.tool.name").is_none_or(str::is_empty) {
        return ToolSpan::Not;
    }
    let mcp = text("mcp.method.name") == Some("tools/call");
    let execute = text("gen_ai.operation.name") == Some("execute_tool");
    match (mcp, execute) {
        (false, false) => ToolSpan::Not,
        (true, _) if is_client(fs) => ToolSpan::Client,
        _ => ToolSpan::Call,
    }
}

/// `SPAN_KIND_CLIENT` is 3.
fn is_client(fs: &FlatSpan<'_>) -> bool {
    match &fs.span.kind {
        Some(EnumValue::Num(n)) => *n == 3,
        Some(EnumValue::Name(s)) => s.eq_ignore_ascii_case("SPAN_KIND_CLIENT"),
        None => false,
    }
}

/// Map a span [`classify`] answered `Call` for. `received_at`, `api_key_id` and the project are
/// re-stamped by the write path; the values here are placeholders until then.
pub(super) fn map(fs: &FlatSpan<'_>, default_project: Option<&str>) -> ToolCall {
    let text = |k: &str| {
        fs.attr(k)
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };
    let start = start_of(fs);
    let end = fs
        .span
        .end_time_unix_nano
        .as_ref()
        .and_then(|n| n.as_i128())
        .and_then(from_nanos);
    let latency_ms = match (start, end) {
        (Some(s), Some(e)) if e >= s => Some((e - s).num_milliseconds().max(0) as u64),
        _ => None,
    };
    let error_type = fs.first(ERROR_TYPE_KEYS).and_then(|v| {
        v.as_str()
            .map(str::to_string)
            .or_else(|| v.as_u64().map(|n| n.to_string()))
            .or_else(|| match v.to_json() {
                Value::Number(n) => Some(n.to_string()),
                _ => None,
            })
    });
    let failed = fs.span.status.as_ref().is_some_and(|s| s.is_error()) || error_type.is_some();
    let trace_id = nonempty(fs.span.trace_id.as_deref());
    let span_id = nonempty(fs.span.span_id.as_deref());
    ToolCall {
        id: match (&trace_id, &span_id) {
            (Some(t), Some(s)) => format!("{t}-{s}"),
            (None, Some(s)) => s.clone(),
            _ => new_id(),
        },
        project_id: text("lighttrack.project_id")
            .or_else(|| default_project.map(str::to_string))
            .unwrap_or_default(),
        trace_id,
        span_id,
        parent_span_id: nonempty(fs.span.parent_span_id.as_deref()),
        ts: start.unwrap_or_else(Timestamp::now),
        received_at: Timestamp::now(),
        latency_ms,
        server: text("service.name").unwrap_or_else(|| "unknown_service".into()),
        tool: text("gen_ai.tool.name").unwrap_or_default(),
        mcp_method: text("mcp.method.name"),
        protocol_version: text("mcp.protocol.version"),
        transport: text("network.transport"),
        status: if failed {
            ToolCallStatus::Error
        } else {
            ToolCallStatus::Success
        },
        error_type,
        arguments: fs.first(ARGUMENT_KEYS).map(|v| payload(v.to_json())),
        result: fs.first(RESULT_KEYS).map(|v| payload(v.to_json())),
        source: "otlp".into(),
        api_key_id: None,
        metadata: metadata_of(fs),
    }
}

/// A captured payload arrives as a JSON *string* (OTel attributes have no object type); keep the
/// structure when it parses, the text when it does not.
fn payload(v: Value) -> Value {
    match &v {
        Value::String(s) if s.trim_start().starts_with(['{', '[']) => {
            serde_json::from_str(s).unwrap_or(v)
        }
        _ => v,
    }
}

fn from_nanos(n: i128) -> Option<Timestamp> {
    i64::try_from(n).ok().map(Timestamp::from_timestamp_nanos)
}

/// Provenance with no column of its own, under `metadata.otel` like an event's.
fn metadata_of(fs: &FlatSpan<'_>) -> Value {
    let mut otel = Map::new();
    let mut put = |k: &str, v: Option<&str>| {
        if let Some(v) = v.filter(|s| !s.is_empty()) {
            otel.insert(k.to_string(), Value::String(v.to_string()));
        }
    };
    put("scope", fs.scope);
    put("span_name", fs.span.name.as_deref());
    put(
        "session_id",
        fs.attr("mcp.session.id").and_then(|v| v.as_str()),
    );
    put(
        "request_id",
        fs.attr("jsonrpc.request.id").and_then(|v| v.as_str()),
    );
    put(
        "operation",
        fs.attr("gen_ai.operation.name").and_then(|v| v.as_str()),
    );
    let mut m = Map::new();
    m.insert("otel".into(), Value::Object(otel));
    Value::Object(m)
}
