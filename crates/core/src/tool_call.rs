//! An observed tool call: one MCP `tools/call` (or GenAI `execute_tool`) span a server exported.
//!
//! A tool call is **not** an [`crate::LlmEvent`] and never becomes one. It has no model, no tokens
//! and no price, and it must not enter cost, usage, limits, rollups or margin: D4 applies limits to
//! incoming LLM traffic, and a `calls` cap that silently started counting tool invocations would
//! mean something different the day an MCP server was connected. So tool calls are rows of their
//! own (`tool_calls`), read through their own routes.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// How a tool call ended. A tool that answered `isError: true` is an `error` with
/// `error_type = "_OTHER"` (the semconv's value); a JSON-RPC failure carries its code.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ToolCallStatus {
    Success,
    Error,
}

impl ToolCallStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            ToolCallStatus::Success => "success",
            ToolCallStatus::Error => "error",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "success" => Some(ToolCallStatus::Success),
            "error" => Some(ToolCallStatus::Error),
            _ => None,
        }
    }
}

/// One stored tool call. `id` is `"<traceId>-<spanId>"`, like an OTLP event's, so a re-exported
/// span is the same row.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ToolCall {
    pub id: String,
    pub project_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trace_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub span_id: Option<String>,
    /// The span's real parent (a client's request span, an agent step). Unlike GenAI events, a
    /// tool call is never reparented: its parent is whatever the exporter said.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_span_id: Option<String>,
    /// Span start.
    pub ts: DateTime<Utc>,
    pub received_at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latency_ms: Option<u64>,
    /// The exporting service (`service.name`).
    pub server: String,
    /// `gen_ai.tool.name`.
    pub tool: String,
    /// `tools/call`, or `None` for a plain GenAI `execute_tool` span.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp_method: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub protocol_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transport: Option<String>,
    pub status: ToolCallStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_type: Option<String>,
    /// Captured only when the server opted in, then redacted on ingest like an event's payload.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arguments: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    /// The door it came through: `otlp`.
    pub source: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_key_id: Option<String>,
    /// OTel provenance (scope, span name) plus the server's redaction stamp.
    #[serde(default)]
    pub metadata: Value,
}

/// A tool call as it sits in a trace: identity, timing and outcome, without the payloads (those are
/// one `GET /v1/tool-calls?trace_id=` away).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ToolCallSpan {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub span_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_span_id: Option<String>,
    pub ts: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latency_ms: Option<u64>,
    pub server: String,
    pub tool: String,
    pub status: ToolCallStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_type: Option<String>,
}

impl From<&ToolCall> for ToolCallSpan {
    fn from(c: &ToolCall) -> Self {
        ToolCallSpan {
            id: c.id.clone(),
            span_id: c.span_id.clone(),
            parent_span_id: c.parent_span_id.clone(),
            ts: c.ts,
            latency_ms: c.latency_ms,
            server: c.server.clone(),
            tool: c.tool.clone(),
            status: c.status,
            error_type: c.error_type.clone(),
        }
    }
}

/// Per `(server, tool)`: how often it was called, how often it failed, how long it took.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ToolCallStats {
    pub server: String,
    pub tool: String,
    pub calls: u64,
    pub errors: u64,
    /// `errors / calls`, rounded to 4 places.
    pub error_rate: f64,
    /// Nearest-rank percentiles over the calls that reported a latency; `None` when none did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub p50_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub p95_ms: Option<u64>,
    pub last_seen: DateTime<Utc>,
}

/// The minimal row a stats read scans: `(server, tool, status, latency_ms, ts)`.
pub type ToolCallSample = (String, String, ToolCallStatus, Option<u64>, DateTime<Utc>);

impl ToolCallStats {
    /// Aggregate scanned rows. Every backend scans the same tuple and calls this, so the numbers
    /// (the percentile rule above all) are identical on SQLite and Postgres by construction.
    /// Ordered by calls descending, then server and tool.
    pub fn aggregate(rows: impl IntoIterator<Item = ToolCallSample>) -> Vec<ToolCallStats> {
        use std::collections::BTreeMap;
        type Acc = (u64, u64, Vec<u64>, DateTime<Utc>);
        let mut by: BTreeMap<(String, String), Acc> = BTreeMap::new();
        for (server, tool, status, latency, ts) in rows {
            let e = by
                .entry((server, tool))
                .or_insert_with(|| (0, 0, Vec::new(), ts));
            e.0 += 1;
            e.1 += u64::from(status == ToolCallStatus::Error);
            e.2.extend(latency);
            e.3 = e.3.max(ts);
        }
        let mut out: Vec<ToolCallStats> = by
            .into_iter()
            .map(|((server, tool), (calls, errors, mut lat, last_seen))| {
                lat.sort_unstable();
                ToolCallStats {
                    server,
                    tool,
                    calls,
                    errors,
                    error_rate: ((errors as f64 / calls as f64) * 10_000.0).round() / 10_000.0,
                    p50_ms: nearest_rank(&lat, 50),
                    p95_ms: nearest_rank(&lat, 95),
                    last_seen,
                }
            })
            .collect();
        out.sort_by(|a, b| {
            b.calls
                .cmp(&a.calls)
                .then_with(|| a.server.cmp(&b.server))
                .then_with(|| a.tool.cmp(&b.tool))
        });
        out
    }
}

/// The nearest-rank percentile of sorted values: the smallest value at or above `pct`% of them.
fn nearest_rank(sorted: &[u64], pct: u64) -> Option<u64> {
    if sorted.is_empty() {
        return None;
    }
    let rank = (pct as usize * sorted.len()).div_ceil(100).max(1);
    sorted.get(rank - 1).copied()
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn at(s: i64) -> DateTime<Utc> {
        Utc.timestamp_opt(1_800_000_000 + s, 0).unwrap()
    }

    #[test]
    fn stats_count_errors_and_take_nearest_rank_percentiles() {
        let ok = ToolCallStatus::Success;
        let err = ToolCallStatus::Error;
        let mut rows: Vec<ToolCallSample> = (1..=10)
            .map(|i| ("pets".into(), "find".into(), ok, Some(i * 10), at(i as i64)))
            .collect();
        rows.push(("pets".into(), "find".into(), err, None, at(30)));
        rows.push(("pets".into(), "delete".into(), err, Some(7), at(5)));
        let s = ToolCallStats::aggregate(rows);
        assert_eq!(s.len(), 2);
        let find = &s[0];
        assert_eq!(
            (find.tool.as_str(), find.calls, find.errors),
            ("find", 11, 1)
        );
        assert_eq!(find.error_rate, 0.0909);
        assert_eq!((find.p50_ms, find.p95_ms), (Some(50), Some(100)));
        assert_eq!(find.last_seen, at(30));
        assert_eq!(
            (s[1].calls, s[1].error_rate, s[1].p95_ms),
            (1, 1.0, Some(7))
        );
    }

    #[test]
    fn a_call_serializes_without_its_absent_fields() {
        let c = ToolCall {
            id: "t-s".into(),
            project_id: "p".into(),
            trace_id: None,
            span_id: None,
            parent_span_id: None,
            ts: at(0),
            received_at: at(1),
            latency_ms: None,
            server: "pets".into(),
            tool: "find".into(),
            mcp_method: Some("tools/call".into()),
            protocol_version: None,
            transport: None,
            status: ToolCallStatus::Success,
            error_type: None,
            arguments: None,
            result: None,
            source: "otlp".into(),
            api_key_id: None,
            metadata: Value::Null,
        };
        let v = serde_json::to_value(&c).unwrap();
        assert!(v.get("arguments").is_none() && v.get("trace_id").is_none());
        assert_eq!(v["status"], "success");
        let back: ToolCall = serde_json::from_value(v).unwrap();
        assert_eq!(back, c);
        assert_eq!(ToolCallSpan::from(&c).tool, "find");
    }
}
