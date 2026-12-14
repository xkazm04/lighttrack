//! Label sessions: a server-owned queue of a comparison's cells, answered by one person, and the
//! result that may certify a judge.

use crate::dsl::*;
use crate::types::*;
use Access::*;
use KeyScope::*;

/// The result block `finish` answers with and a session read embeds.
const RESULT: &str =
    "{ answered, remaining, table?: { pass_pass, pass_fail, fail_pass, fail_fail }, \
     kappa?, interval?: { lo, hi, decided, labels_to_decide?, method }, kappa_bar, recorded, \
     not_recorded?: not_blind|unanswered|unmeasurable, calibration?: CalibrationRecord, \
     trust: { trust, reasons?, calibration?, interval? }, \
     next: { step: decided|undecided|stop|continue, labels_to_decide? }, labels_saved? }";

pub(crate) const ENDPOINTS: &[Endpoint] = &[
    Endpoint {
        id: "create_label_session",
        method: Method::Post,
        path: "/v1/label-sessions",
        access: Key(Manage),
        mutating: true,
        ground_truth: true,
        cli: Some(&["labels", "sprint"]),
        params: &[
            br("benchmark_id", JsonTy::String, "the benchmark whose comparison is labelled"),
            br("labeler", JsonTy::String, "who is answering"),
            b("project_id", JsonTy::String, "project id (required with an admin key)"),
            b("matrix", JsonTy::String, "a matrix id; omit or `latest` for the newest comparison"),
            b("budget", JsonTy::Integer, "most cells to ask about (default 40, max 400): half from the cells the judge failed, half from those it passed"),
            b("dimension", JsonTy::String, "measure one rubric dimension; omit for the overall verdict, the only one a gate reads"),
            b("threshold", JsonTy::Number, "pass line of a dimension session (default 0.7). The overall verdict uses the rubric's own; another value is a 400 (`threshold_not_rubric`)"),
            b("blind", JsonTy::Boolean, "default true. `false` shows the judge's verdict with each item, and such a session never writes a calibration"),
        ],
        response: TypeRef::Named("LabelSession"),
        doc: "Open a label session: sample a fixed queue from a comparison's cells and pin its order.",
        surface: "label_sessions",
        ..Endpoint::DEFAULT
    },
    Endpoint {
        id: "list_label_sessions",
        method: Method::Get,
        path: "/v1/label-sessions",
        access: Key(Read),
        cli: Some(&["labels", "sessions"]),
        params: &[
            q("project", ""),
            qt("limit", JsonTy::Integer, "most sessions to return, newest first (default 20, max 200)"),
        ],
        response: TypeRef::Untyped("{ sessions: [LabelSession] }, newest first."),
        doc: "A project's label sessions, newest first.",
        surface: "label_sessions",
        ..Endpoint::DEFAULT
    },
    Endpoint {
        id: "get_label_session",
        method: Method::Get,
        path: "/v1/label-sessions/{id}",
        access: Key(Read),
        cli: Some(&["labels", "sprint"]),
        params: &[p("id", "label session id"), q("project", "")],
        response: TypeRef::Untyped(
            "{ session: LabelSession, result } with result as `finish` reports it. While a blind \
             session is open, result carries the counts and no table, kappa or interval.",
        ),
        doc: "One label session and what it has measured.",
        surface: "label_sessions",
        ..Endpoint::DEFAULT
    },
    Endpoint {
        id: "next_label_session_item",
        method: Method::Get,
        path: "/v1/label-sessions/{id}/next",
        access: Key(Read),
        cli: Some(&["labels", "sprint"]),
        params: &[
            p("id", "label session id"),
            q("project", ""),
            qt("after", JsonTy::Integer, "skip to the first unanswered item after this position (wraps around)"),
        ],
        response: TypeRef::Untyped(
            "{ session_id, status, answered, remaining, total, stop?: futile, labels_saved?, \
             item: { position, total, subject, case_index, input, candidate, candidate_truncated, \
             rubric, dimension } | null }. A blind session's item carries nothing of the judge's; \
             a non-blind one adds a `judge` block. `stop: futile` means agreement on every \
             unanswered item could no longer clear the bar.",
        ),
        doc: "The next unanswered item of a label session, blind unless the session is not.",
        surface: "label_sessions",
        ..Endpoint::DEFAULT
    },
    Endpoint {
        id: "finish_label_session",
        method: Method::Post,
        path: "/v1/label-sessions/{id}/finish",
        access: Key(Manage),
        mutating: true,
        ground_truth: true,
        idempotent: true,
        cli: Some(&["labels", "sprint"]),
        params: &[
            p("id", "label session id"),
            b("project_id", JsonTy::String, "project id (an admin key may omit it)"),
        ],
        response: TypeRef::Untyped(RESULT),
        doc: "End a label session if it can be ended. Writes a calibration only when the whole queue is answered blind, or when the judge can no longer clear the bar (`untrusted`); calling it again returns the same record.",
        surface: "label_sessions",
        ..Endpoint::DEFAULT
    },
];
