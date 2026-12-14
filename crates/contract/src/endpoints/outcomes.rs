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
    Endpoint {
        id: "get_outcome_coverage",
        method: Method::Get,
        path: "/v1/outcomes/coverage",
        access: Key(Read),
        params: &[
            q("project", ""),
            q("policy", "the outcome policy to read under; omit for the project's most recently written one"),
            qt("version", JsonTy::Integer, "that policy's version; omit for the newest"),
        ],
        response: TypeRef::Untyped(
            "{ project_id, policies: [name], policy: OutcomePolicy|null, answers, outcomes, \
             signals: [{ signal, count, meaning }], hand_labels, outcome_trust_mode: report|gate, \
             truncated } and, when a policy exists: answers_with_outcomes, settled, settled_pass, \
             settled_fail, pending, no_signal, unusable, unusable_reasons[], unresolved, ambiguous, \
             derived: { labeler, labels, pass, fail }, agreement: [{ judge, rubric_id, dimension, \
             kappa, n, kappa_bar, judge_passes_corrected, corrected, trust, reasons[], \
             label_source, calibration_id, created_at }]. `settled` is what a derive would decide \
             now; `derived` is what the label ledger holds.",
        ),
        mcp: Some(McpTool {
            name: "get_outcome_coverage",
            description: "How much of what a project served has an outcome, and what its outcome policy makes of it (M32): answers, outcomes arrived per signal, how many are settled / pending / unresolved, the pass/fail labels derived from them, and the judge's agreement with those labels (kappa, n, how many of the answers the world corrected the judge passed anyway, and the resulting outcome trust). `hand_labels: 0` means that agreement was measured with no label anybody typed. Read-only: it derives nothing.",
            args: &["project", "policy", "version"],
            ..McpTool::DEFAULT
        }),
        cli: Some(&["outcomes", "status"]),
        render_kind: Some("get_outcome_coverage"),
        doc: "Outcome coverage for one project under one policy: arrived, settled, derived, and the judge's agreement with the result.",
        surface: "outcomes",
        ..Endpoint::DEFAULT
    },
    Endpoint {
        id: "put_outcome_policy",
        method: Method::Put,
        path: "/v1/projects/{id}/outcome-policies/{name}",
        access: Key(Manage),
        mutating: true,
        idempotent: true,
        ground_truth: true,
        params: &[
            p("id", "project id"),
            p("name", "policy name: lowercase letters, digits, '-', '_', '.'; it becomes the `<policy>` in the labeler `outcome:<policy>@v<n>`"),
        ],
        // The rule document itself is the body (`lighttrack-outcome-policy/1`): `signals` maps a
        // signal name to pass | fail | ignore | reference, and `reference` lists the comparators
        // (`answer_ptr`, `ref_ptr`, `op`: normalized_equal | member_of) a reference signal needs.
        body: Some(TypeRef::Named("PolicyRule")),
        response: TypeRef::Named("OutcomePolicy"),
        cli: Some(&["outcomes", "policy", "set"]),
        doc: "Write an outcome policy: what each signal means. A rule equal to the newest stored one answers that version; any other rule becomes version n+1. A version is never edited, because every derived label names the one that produced it.",
        surface: "outcomes",
        ..Endpoint::DEFAULT
    },
    Endpoint {
        id: "list_outcome_policies",
        method: Method::Get,
        path: "/v1/projects/{id}/outcome-policies",
        access: Key(Read),
        params: &[pm("id", "project", "project id")],
        response: TypeRef::Untyped(
            "{ policies: [OutcomePolicy] } — every version of every policy, by name, newest version first.",
        ),
        mcp: Some(McpTool {
            name: "list_outcome_policies",
            description: "A project's outcome policies (M32), every version: which signals each one reads as a pass, a fail or a reference answer, how long an outcome must stand before it counts (`settle_secs`), and the comparators a reference is matched with. A derived label's labeler `outcome:<policy>@v<n>` names one of these rows.",
            args: &["id"],
            ..McpTool::DEFAULT
        }),
        cli: Some(&["outcomes", "policy", "list"]),
        render_kind: Some("list_outcome_policies"),
        doc: "Every version of a project's outcome policies.",
        surface: "outcomes",
        ..Endpoint::DEFAULT
    },
    Endpoint {
        id: "derive_outcome_labels",
        method: Method::Post,
        path: "/v1/projects/{id}/outcome-policies/{name}/derive",
        access: Key(Manage),
        mutating: true,
        idempotent: true,
        ground_truth: true,
        params: &[
            p("id", "project id"),
            p("name", "policy name"),
            b("version", JsonTy::Integer, "the policy version to derive under; omit for the newest"),
            b("dry_run", JsonTy::Boolean, "count what would be written and write nothing"),
        ],
        response: TypeRef::Untyped(
            "{ project_id, policy, version, labeler, dry_run, outcomes, answers_with_outcomes, \
             settled, pass, fail, written, unchanged, superseded, pending, no_signal, unusable, \
             unusable_reasons[], unresolved, ambiguous, truncated } — `written` labels are new, \
             `unchanged` were already derived, `superseded` are answers whose stored label a later \
             outcome now contradicts (the label stands; a new policy version re-derives).",
        ),
        cli: Some(&["outcomes", "derive"]),
        doc: "Derive one label per settled answer from its outcomes under one policy version: labeler `outcome:<name>@v<n>`, a deterministic id, the reference in `note`. Idempotent, and never rewrites a label.",
        surface: "outcomes",
        ..Endpoint::DEFAULT
    },
];
