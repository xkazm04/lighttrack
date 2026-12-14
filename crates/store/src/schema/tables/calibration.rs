//! The calibration track's own tables: what a person was asked, in what order, and how it ended.

use super::super::model::{Column as C, Index as I, Kind::*, Table};

pub static LABEL_SESSIONS: Table = Table::new(
    "label_sessions",
    &[
        C::new("id", Text).pk(),
        C::new("project_id", Text).nn(),
        C::new("benchmark_id", Text).nn(),
        C::new("matrix_id", Text)
            .nn()
            .doc("the comparison whose cells are labelled"),
        C::new("rubric_id", Text),
        C::new("rubric_version", Int32),
        C::new("judge", Text).nn().doc("canonical provider/model"),
        C::new("dimension", Text).doc("NULL = the overall verdict, the one a gate reads"),
        C::new("threshold", Real)
            .nn()
            .doc("the pass line both sides are read at"),
        C::new("labeler", Text).nn(),
        C::new("blind", Bool)
            .nn()
            .doc("false = the judge's verdict was shown; such a session never certifies"),
        C::new("budget", Int32).nn(),
        C::new("strata", Json).nn().doc(
            "{judge_fail, judge_pass}: the eligible cells the queue was sampled from, which the \
             sample is reweighted to",
        ),
        C::new("excluded", Json)
            .nn()
            .doc("{no_candidate, already_labelled}: cells that could not be asked about"),
        C::new("queue", Json).nn().doc(
            "JSON array of {score_id, case_key} in the order asked, pinned at creation. Carries \
             no stratum: a stored queue read back says nothing about the judge",
        ),
        C::new("status", Text).nn().doc("open | finished | stopped"),
        C::new("stop_reason", Text).doc("why a stopped session stopped (futile)"),
        C::new("calibration_id", Text).doc("the calibration this session wrote, if it wrote one"),
        C::new("created_at", Ts).nn(),
        C::new("finished_at", Ts),
    ],
)
.doc(
    "One sitting in which a person labels a fixed queue of a comparison's cells. The server owns \
     the queue, so which cells are labelled and when to stop are not the labeler's to choose.",
)
.indexes(&[I::new(
    "idx_label_sessions_project",
    "project_id, created_at",
)]);
