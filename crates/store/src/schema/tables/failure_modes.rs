//! Failure modes (M34): the versioned lists, the cheap look at each trace, and which traces show
//! which mode.

use super::super::model::{Column as C, Index as I, Kind::*, Table};

pub static FAILURE_TAXONOMIES: Table = Table::new(
    "failure_taxonomies",
    &[
        C::new("id", Text).pk(),
        C::new("project_id", Text).nn(),
        C::new("name", Text).nn(),
        C::new("version", Int32)
            .nn()
            .doc("1, 2, ... per name, assigned by the server"),
        C::new("status", Text).nn().doc("draft | frozen"),
        C::new("modes", Json)
            .nn()
            .doc("[core::FailureMode]; read whole, never filtered"),
        C::new("traces_read", Int).nn(),
        C::new("last_new_mode_at", Int)
            .doc("position of the trace that last added a mode; far below traces_read = saturated"),
        C::new("proposed_by", Text).nn(),
        C::new("created_at", Ts).nn(),
        C::new("frozen_at", Ts),
        C::new("frozen_by", Text)
            .doc("the key id that froze it, or `admin`; the record of who approved the names"),
    ],
)
.unique(&["project_id, name, version"])
.doc(
    "One version of a project's failure-mode list (M34). Editable while a draft; once frozen it \
     never changes, because every annotation is counted under the version it names. The unique key \
     is what stops two concurrent posts from taking one version.",
)
.indexes(&[I::new(
    "idx_failure_taxonomies_project",
    "project_id, status, frozen_at",
)
.doc("The summary's default: a project's newest frozen list.")]);

pub static TRACE_SCREENS: Table = Table::new(
    "trace_screens",
    &[
        C::new("id", Text).pk(),
        C::new("project_id", Text).nn(),
        C::new("trace_id", Text).nn(),
        C::new("screener", Text)
            .nn()
            .doc("rules/<n> | model:<judge spec>/<n>; suspicions compare only within one"),
        C::new("suspicion", Real).nn(),
        C::new("signals", Json).nn(),
        C::new("evidence_digest", Text).nn(),
        C::new("admitted_by", Text)
            .doc("suspicion | random | error; NULL = screened, not sent to the judge"),
        C::new("cost_usd", Real),
        C::new("created_at", Ts).nn(),
    ],
)
.unique(&["project_id, trace_id, screener, evidence_digest"])
.doc(
    "One screener's look at one trace (M34). Never a score: a score of any kind takes its trace \
     out of the judge's work list. Writing the same look again replaces the row and keeps its id. \
     Only `admitted_by = 'random'` rows may support an estimate of a share of traffic.",
)
.indexes(&[
    I::new("idx_trace_screens_project", "project_id, created_at")
        .doc("The listing: one project, newest first."),
]);

pub static TRACE_ANNOTATIONS: Table = Table::new(
    "trace_annotations",
    &[
        C::new("id", Text).pk(),
        C::new("project_id", Text).nn(),
        C::new("trace_id", Text).nn(),
        C::new("taxonomy_id", Text)
            .nn()
            .doc("a frozen failure_taxonomies row of the same project"),
        C::new("modes", Json).nn().doc(
            "[core::ModeHit] as compact JSON; the mode filter matches its `\"key\":\"...\"` text",
        ),
        C::new("none_fit", Bool)
            .nn()
            .doc("it failed in a way no mode names"),
        C::new("annotator", Text).nn(),
        C::new("evidence_digest", Text).nn(),
        C::new("cost_usd", Real),
        C::new("created_at", Ts).nn(),
    ],
)
.unique(&["project_id, trace_id, taxonomy_id, evidence_digest"])
.doc(
    "Which modes of one frozen taxonomy a trace shows (M34). A trace read again after it changed \
     has a second row under the new digest; the summary counts the newest one.",
)
.indexes(&[I::new(
    "idx_trace_annotations_taxonomy",
    "project_id, taxonomy_id, created_at",
)
.doc("The listing and the summary: one taxonomy's annotations.")]);
