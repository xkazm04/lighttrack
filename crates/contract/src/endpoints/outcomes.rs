//! The outcome ledger (track residue, M32): what happened to an answer after it was served.
//!
//! An outcome is a neutral fact — a signal name and a value, reported against an event or a trace.
//! Whether a signal means "good" is not decided here: a manage-scoped policy maps signals to
//! verdicts, so the key that may report a fact is not the key that may decide what it counts as.

use crate::dsl::*;
use crate::types::*;
use Access::*;
use KeyScope::*;

pub(crate) const ENDPOINTS: &[Endpoint] = &[
    Endpoint {
        id: "post_outcome",
        method: Method::Post,
        path: "/v1/outcomes",
        access: Key(Ingest),
        mutating: true,
        ground_truth: true,
        // A typed body rather than loose params: `value` is any JSON (a number, a boolean, an
        // object), which a per-field type column cannot say. `subject` is 'event:<id>' or
        // 'trace:<id>'; `tool_call:` is reserved and refused. `id` is the client's replay key.
        body: Some(TypeRef::Named("Outcome")),
        response: TypeRef::Named("Outcome"),
        cli: Some(&["outcomes", "add"]),
        doc: "Report one outcome — what happened to an answer after it was served. The signal is a neutral fact; a policy, not the reporter, decides what it means.",
        replay: Some("`id`, when the client sends one"),
        surface: "outcomes",
        ..Endpoint::DEFAULT
    },
    Endpoint {
        id: "list_outcomes",
        method: Method::Get,
        path: "/v1/outcomes",
        access: Key(Read),
        paged: true,
        params: &[
            q("project", ""),
            q("subject", "'event:<id>' or 'trace:<id>'"),
            q("signal", "only outcomes carrying exactly this signal"),
            q("since", "RFC3339 `observed_at` lower bound (inclusive)"),
            q("until", "RFC3339 `observed_at` upper bound (exclusive)"),
            qt("limit", JsonTy::Integer, ""),
            q("cursor", "opaque keyset cursor from a previous page"),
        ],
        // `paged` with the cursor in the body, the same shape `list_labels` answers in.
        response: TypeRef::Untyped(
            "{ outcomes: [Outcome], next_cursor } — the cursor rides in the body here, not a header.",
        ),
        mcp: Some(McpTool {
            name: "list_outcomes",
            description: "The outcome ledger (M32): what happened to an answer after it was served — a signal name and value reported against an event or a trace, newest first. Narrow with `subject` (`event:<id>` / `trace:<id>`), `signal`, or a `since`/`until` window on when it was observed.",
            args: &["project", "subject", "signal", "since", "until", "limit", "cursor"],
            ..McpTool::DEFAULT
        }),
        cli: Some(&["outcomes", "list"]),
        render_kind: Some("list_outcomes"),
        doc: "The outcome ledger, newest observed first.",
        surface: "outcomes",
        ..Endpoint::DEFAULT
    },
];
