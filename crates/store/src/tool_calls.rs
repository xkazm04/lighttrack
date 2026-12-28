//! The query side of the `tool_calls` surface: the filter and page shapes the four trait methods
//! take, beside their event twins ([`crate::EventFilter`], [`crate::EventPage`]).

use lighttrack_core::time::Timestamp;

use lighttrack_core::ToolCall;

/// The largest page a tool-call listing returns.
pub const MAX_TOOL_CALL_PAGE: usize = 1000;

/// Optional, AND-combined predicates for [`crate::Store::list_tool_calls`] and
/// [`crate::Store::tool_call_stats`]. `cursor` is an opaque token from a previous page
/// ([`ToolCallPage::next_cursor`]) encoding a `(ts, id)` keyset position; the stats read ignores
/// it, and ignores `trace_id` and `status` too (a stats row already splits by outcome).
#[derive(Debug, Clone, Default)]
pub struct ToolCallFilter {
    pub server: Option<String>,
    pub tool: Option<String>,
    /// `success` | `error`.
    pub status: Option<String>,
    pub trace_id: Option<String>,
    /// Inclusive lower bound on `ts`.
    pub since: Option<Timestamp>,
    /// Exclusive upper bound on `ts`.
    pub until: Option<Timestamp>,
    pub cursor: Option<String>,
}

/// One page of tool calls, newest first, and the cursor for the next when more remain.
#[derive(Debug, Clone)]
pub struct ToolCallPage {
    pub calls: Vec<ToolCall>,
    pub next_cursor: Option<String>,
}
