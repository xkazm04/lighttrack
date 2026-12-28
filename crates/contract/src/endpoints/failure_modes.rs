//! Failure modes (M34): the versioned lists of ways a project's traces go wrong, the cheap screen
//! of each trace, which traces show which mode, and the counts.
//!
//! Every write here is `ground_truth`. A list decides what counts as a failure and a tag decides
//! where one is counted, so a key an agent under measurement holds may touch neither.

use crate::dsl::*;
use crate::types::*;
use Access::*;
use KeyScope::*;

const MODES: Param = Param {
    name: "modes",
    kind: ParamKind::Body,
    ty: JsonTy::Array,
    required: true,
    doc: "the named ways traces fail, 1 to 40: { key, title, definition, exclusions?, example_trace_ids? }",
    schema: Some(crate::nested::FAILURE_MODES),
    ..Param::DEFAULT
};

pub(crate) const ENDPOINTS: &[Endpoint] = &[
    Endpoint {
        id: "create_failure_taxonomy",
        method: Method::Post,
        path: "/v1/failure-taxonomies",
        access: Key(Manage),
        mutating: true,
        ground_truth: true,
        params: &[
            br("name", JsonTy::String, "the list's name; posting a name again makes its next version"),
            MODES,
            b("project_id", JsonTy::String, "project id (required with an admin key)"),
            b("traces_read", JsonTy::Integer, "how many traces were read to write this list"),
            b("last_new_mode_at", JsonTy::Integer, "position, in reading order, of the trace that last added a mode; far below `traces_read` means the reading had stopped finding new ones"),
            b("proposed_by", JsonTy::String, "who wrote it: a model spec or a person (default: the calling key)"),
        ],
        response: TypeRef::Named("FailureTaxonomy"),
        mcp: Some(McpTool {
            name: "create_failure_taxonomy",
            description: "Write a draft list of failure modes (M34): the named ways this project's traces go wrong. It is stored as a draft under the next version of its name, and nothing is counted under it until it is frozen. To change a frozen list, post the whole new list under the same name. Read real traces first: a mode nobody saw is counted as never happening, which reads like a finding.",
            read_only: false,
            args: &["project_id", "name", "modes", "traces_read", "last_new_mode_at", "proposed_by"],
            ..McpTool::DEFAULT
        }),
        render_kind: Some("get_failure_taxonomy"),
        doc: "Write a failure-mode list as a draft. The server assigns the version: 1 for a new name, otherwise one more than the newest.",
        surface: "failure_modes",
        ..Endpoint::DEFAULT
    },
    Endpoint {
        id: "list_failure_taxonomies",
        method: Method::Get,
        path: "/v1/failure-taxonomies",
        access: Key(Read),
        params: &[
            q("project", ""),
            qe("status", &["draft", "frozen"], "only lists in this state"),
        ],
        response: TypeRef::Untyped(
            "{ taxonomies: [FailureTaxonomy] } — every version, by name, newest version first.",
        ),
        mcp: Some(McpTool {
            name: "list_failure_taxonomies",
            description: "A project's failure-mode lists (M34), every version: draft or frozen, how many modes, how many traces were read to write it, and which key froze it. `frozen_by` is the record of who approved the names. Agents may freeze, so it does not by itself mean a person read them.",
            args: &["project", "status"],
            ..McpTool::DEFAULT
        }),
        cli: Some(&["failures", "list"]),
        render_kind: Some("list_failure_taxonomies"),
        doc: "Every version of a project's failure-mode lists.",
        surface: "failure_modes",
        ..Endpoint::DEFAULT
    },
    Endpoint {
        id: "get_failure_taxonomy",
        method: Method::Get,
        path: "/v1/failure-taxonomies/{id}",
        access: Key(Read),
        params: &[pm("id", "taxonomy", "failure taxonomy id")],
        response: TypeRef::Named("FailureTaxonomy"),
        mcp: Some(McpTool {
            name: "get_failure_taxonomy",
            description: "One failure-mode list (M34) in full: each mode's key, definition, what looks like it and does not count, and example traces. Read the definitions before quoting a count from get_failure_modes.",
            args: &["id"],
            ..McpTool::DEFAULT
        }),
        cli: Some(&["failures", "show"]),
        render_kind: Some("get_failure_taxonomy"),
        doc: "One failure-mode list with its definitions.",
        surface: "failure_modes",
        ..Endpoint::DEFAULT
    },
    Endpoint {
        id: "update_failure_taxonomy",
        method: Method::Put,
        path: "/v1/failure-taxonomies/{id}",
        access: Key(Manage),
        mutating: true,
        idempotent: true,
        ground_truth: true,
        params: &[
            pm("id", "taxonomy", "failure taxonomy id"),
            MODES,
            b("name", JsonTy::String, "may repeat the list's name; a different one is a 400"),
            b("traces_read", JsonTy::Integer, "omit to keep the stored count"),
            b("last_new_mode_at", JsonTy::Integer, "omit to keep the stored position"),
            b("proposed_by", JsonTy::String, "omit to keep the stored author"),
        ],
        response: TypeRef::Named("FailureTaxonomy"),
        cli: Some(&["failures", "edit"]),
        doc: "Replace a draft's modes. A frozen list is a 409: post a new version under the same name instead.",
        surface: "failure_modes",
        ..Endpoint::DEFAULT
    },
    Endpoint {
        id: "freeze_failure_taxonomy",
        method: Method::Post,
        path: "/v1/failure-taxonomies/{id}/freeze",
        access: Key(Manage),
        mutating: true,
        ground_truth: true,
        params: &[pm("id", "taxonomy", "failure taxonomy id")],
        response: TypeRef::Named("FailureTaxonomy"),
        mcp: Some(McpTool {
            name: "freeze_failure_taxonomy",
            description: "Freeze a draft failure-mode list (M34) so traces can be tagged under it. This cannot be undone: a frozen list never changes, and a correction is a new version whose counts start again from zero. The calling key is recorded as `frozen_by`, so unless the user has read the definitions, ask before freezing.",
            read_only: false,
            args: &["id"],
            ..McpTool::DEFAULT
        }),
        cli: Some(&["failures", "freeze"]),
        render_kind: Some("get_failure_taxonomy"),
        doc: "Freeze a draft for good, recording the key that did it. Freezing twice is a 409.",
        surface: "failure_modes",
        ..Endpoint::DEFAULT
    },
    Endpoint {
        id: "post_trace_screens",
        method: Method::Post,
        path: "/v1/trace-screens",
        access: Key(Ingest),
        mutating: true,
        idempotent: true,
        ground_truth: true,
        // One object or an array of them, which a per-field type column cannot say.
        body: Some(TypeRef::Untyped(
            "one TraceScreen or an array of up to 500: { trace_id, screener, suspicion (0..1), \
             signals?, evidence_digest, admitted_by?: suspicion|random|error, cost_usd?, \
             project_id? }",
        )),
        response: TypeRef::Untyped(
            "{ screens: [TraceScreen] } — as stored, in the order sent. All of a batch is stored or none.",
        ),
        machine: true,
        doc: "Record the cheap look a screener took at one trace or many. The same (trace, screener, evidence_digest) replaces the stored row, `admitted_by` included.",
        replay: Some("(project, trace_id, screener, evidence_digest)"),
        surface: "failure_modes",
        ..Endpoint::DEFAULT
    },
    Endpoint {
        id: "list_trace_screens",
        method: Method::Get,
        path: "/v1/trace-screens",
        access: Key(Read),
        paged: true,
        params: &[
            q("project", ""),
            q("trace_id", "only this trace's screens"),
            q("screener", "only this screener's, e.g. `rules/1`"),
            qe("admitted_by", &["suspicion", "random", "error"], "only traces handed to the judge for this reason"),
            qt("limit", JsonTy::Integer, ""),
            q("cursor", "opaque keyset cursor from a previous page"),
        ],
        response: TypeRef::Untyped(
            "{ screens: [TraceScreen], next_cursor? } — newest first; the cursor rides in the body here, not a header.",
        ),
        machine: true,
        doc: "Trace screens, newest first.",
        surface: "failure_modes",
        ..Endpoint::DEFAULT
    },
    Endpoint {
        id: "post_trace_annotations",
        method: Method::Post,
        path: "/v1/trace-annotations",
        access: Key(Ingest),
        mutating: true,
        idempotent: true,
        ground_truth: true,
        body: Some(TypeRef::Untyped(
            "one TraceAnnotation or an array of up to 500: { trace_id, taxonomy_id, modes: \
             [{ key, score (0..1), evidence_span_id? }], none_fit?, annotator, evidence_digest, \
             cost_usd?, project_id? }. Empty `modes` with `none_fit` false means no failure was seen",
        )),
        response: TypeRef::Untyped(
            "{ annotations: [TraceAnnotation] } — as stored, in the order sent. All of a batch is stored or none.",
        ),
        machine: true,
        doc: "Record which modes of one frozen list a trace shows. A draft is a 409, another project's list a 404. The same (trace, taxonomy, evidence_digest) replaces the stored row.",
        replay: Some("(project, trace_id, taxonomy_id, evidence_digest)"),
        surface: "failure_modes",
        ..Endpoint::DEFAULT
    },
    Endpoint {
        id: "list_trace_annotations",
        method: Method::Get,
        path: "/v1/trace-annotations",
        access: Key(Read),
        paged: true,
        params: &[
            q("project", ""),
            q("taxonomy", "only annotations under this failure taxonomy id"),
            q("mode", "only annotations tagging this mode key"),
            q("trace_id", "only this trace's annotations"),
            qt("limit", JsonTy::Integer, ""),
            q("cursor", "opaque keyset cursor from a previous page"),
        ],
        response: TypeRef::Untyped(
            "{ annotations: [TraceAnnotation], next_cursor? } — newest first; the cursor rides in the body here, not a header.",
        ),
        mcp: Some(McpTool {
            name: "list_trace_annotations",
            description: "Which traces show which failure mode (M34), newest first. Narrow with `taxonomy`, `mode` or `trace_id`, then open a trace with get_trace to see it for yourself. The traces were picked for reading, most because they looked suspicious, so counting these rows does not give a rate. A trace read again after it changed has more than one row; get_failure_modes counts it once.",
            args: &["project", "taxonomy", "mode", "trace_id", "limit", "cursor"],
            ..McpTool::DEFAULT
        }),
        render_kind: Some("list_trace_annotations"),
        doc: "Trace annotations, newest first.",
        surface: "failure_modes",
        ..Endpoint::DEFAULT
    },
    Endpoint {
        id: "get_failure_modes",
        method: Method::Get,
        path: "/v1/failure-modes/summary",
        access: Key(Read),
        params: &[
            q("project", "required with an admin key"),
            q("taxonomy", "a failure taxonomy id; omit for the most recently frozen one"),
            qe("bucket", &["day", "week"], "how `buckets` are cut, in UTC (default day; a week starts on Monday)"),
        ],
        response: TypeRef::Untyped(
            "{ project_id, state: no_taxonomy|draft_only|nothing_tagged|tagged, note, taxonomy? } \
             and, once a list is frozen: bucket, traces_tagged, none_fit, clean, random_traces, \
             random_admitted, modes: [{ key, title, tagged, first_seen?, last_seen?, \
             example_trace_ids, buckets: [{ start, count }], estimated_share? }]. `tagged` is a \
             count of traces picked for reading, not a rate. `estimated_share` uses only traces \
             admitted at random and is absent below 30 of them. Times are when the trace happened, \
             not when it was tagged.",
        ),
        mcp: Some(McpTool {
            name: "get_failure_modes",
            description: "How a project's traces fail (M34): for each mode of a frozen list, how many tagged traces show it, when it was first and last seen, and example traces to open. The counts come mostly from traces picked because they looked suspicious, so they are NOT rates: never divide `tagged` by anything or say 'x% of traffic' from it. The only share of traffic is `estimated_share`, measured on randomly picked traces and absent when there are fewer than 30. `state` separates no list, a draft list and nothing tagged yet from a real zero; repeat `note` when you report numbers.",
            args: &["project", "taxonomy", "bucket"],
            ..McpTool::DEFAULT
        }),
        cli: Some(&["failures", "summary"]),
        render_kind: Some("get_failure_modes"),
        doc: "How often each mode of one frozen list was seen, since when, and in which traces.",
        surface: "failure_modes",
        ..Endpoint::DEFAULT
    },
];
