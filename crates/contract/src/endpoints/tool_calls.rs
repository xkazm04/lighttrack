//! Observed MCP tool calls (mcp-forge): the rows the OTLP door writes from `tools/call` and
//! `execute_tool` spans. Never events, so never in cost, usage, limits or rollups.

use crate::dsl::*;
use crate::types::*;
use Access::*;
use KeyScope::*;

pub(crate) const ENDPOINTS: &[Endpoint] = &[
    Endpoint {
        id: "list_tool_calls",
        method: Method::Get,
        path: "/v1/tool-calls",
        access: Key(Read),
        paged: true,
        params: &[
            q("project", ""),
            q("server", "the MCP server (its OTel service.name)"),
            q("tool", "exact tool name"),
            qe("status", &["success", "error"], "keep only calls of this outcome"),
            q("trace_id", "only calls in this trace"),
            q("since", "RFC3339 lower bound on the call's start (inclusive)"),
            q("until", "RFC3339 upper bound on the call's start (exclusive)"),
            qt("limit", JsonTy::Integer, "max calls (default 50, max 1000)"),
            q("cursor", "keyset cursor from a prior call's next_cursor"),
        ],
        response: TypeRef::Untyped(
            "[{ id, project_id, trace_id, span_id, parent_span_id, ts, received_at, latency_ms, \
             server, tool, mcp_method, protocol_version, transport, status, error_type, \
             arguments?, result?, source, api_key_id, metadata }], newest first. arguments and \
             result are present only when the server opted into capture, and are redacted.",
        ),
        mcp: Some(McpTool {
            name: "list_tool_calls",
            description: "Recent MCP tool calls recorded from connected servers' OTLP spans, newest first: which tool, how long, success or error (error_type `_OTHER` = the tool returned isError). Filter by project/server/tool/status/trace/time window; page with `cursor`.",
            args: &[
                "project", "server", "tool", "status", "trace_id", "since", "until", "limit",
                "cursor",
            ],
            ..McpTool::DEFAULT
        }),
        cli: Some(&["mcp", "calls"]),
        render_kind: Some("list_tool_calls"),
        doc: "Observed MCP tool calls, newest first; keyset pagination through `X-Next-Cursor`.",
        surface: "tool_calls",
        ..Endpoint::DEFAULT
    },
    Endpoint {
        id: "get_tool_call_stats",
        method: Method::Get,
        path: "/v1/tool-calls/stats",
        access: Key(Read),
        params: &[
            q("project", ""),
            q("server", "the MCP server (its OTel service.name)"),
            q("since", "RFC3339 lower bound on the call's start (inclusive)"),
            q("until", "RFC3339 upper bound on the call's start (exclusive)"),
        ],
        response: TypeRef::Untyped(
            "[{ server, tool, calls, errors, error_rate, p50_ms?, p95_ms?, last_seen }], most \
             called first. Percentiles are nearest-rank over the calls that reported a latency.",
        ),
        mcp: Some(McpTool {
            name: "get_tool_call_stats",
            description: "Per-tool production health of connected MCP servers: calls, errors, error rate, p50/p95 latency and last seen, over an optional time window. Read it beside the tool-use eval's pass rate to see which tool fails in production.",
            args: &["project", "server", "since", "until"],
            ..McpTool::DEFAULT
        }),
        cli: Some(&["mcp", "report"]),
        render_kind: Some("get_tool_call_stats"),
        doc: "Per-tool call counts, error rate and latency percentiles.",
        surface: "tool_calls",
        ..Endpoint::DEFAULT
    },
];
