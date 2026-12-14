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

pub static LABEL_SPLITS: Table = Table::new(
    "label_splits",
    &[
        C::new("id", Text).pk(),
        C::new("project_id", Text).nn(),
        C::new("rubric_id", Text).nn(),
        C::new("judge", Text).nn().doc("canonical provider/model"),
        C::new("benchmark_id", Text).doc("set when the split was limited to one benchmark"),
        C::new("pairs_digest", Text)
            .nn()
            .doc("sha256 over the sorted labelled subjects and their human class"),
        C::new("train_n", Int32).nn(),
        C::new("sealed_n", Int32).nn(),
        C::new("train_cases", Int32).nn(),
        C::new("sealed_cases", Int32).nn(),
        C::new("train_stock", Json).nn().doc(
            "the stock judge on the train half: {threshold, n, kappa, kappa_lo, kappa_hi, table}",
        ),
        C::new("unsealed_at", Ts).doc("NULL until the one unseal"),
        C::new("unsealed_trial_id", Text),
        C::new("sealed_result", Json)
            .doc("stock and the chosen candidate on the sealed half, written by the one unseal"),
        C::new("accepted_rubric_id", Text).doc("the rubric version minted from a better result"),
        C::new("created_at", Ts).nn(),
    ],
)
.doc(
    "The labelled pairs of one (rubric, judge), cut into a train half and a sealed half by a rule \
     on the case. The sealed half is read once.",
)
.indexes(&[I::new(
    "idx_label_splits_rubric",
    "project_id, rubric_id, created_at",
)]);

pub static JUDGE_TRIALS: Table = Table::new(
    "judge_trials",
    &[
        C::new("id", Text).pk(),
        C::new("project_id", Text).nn(),
        C::new("split_id", Text).nn(),
        C::new("kind", Text).nn().doc("threshold | judge_model"),
        C::new("candidate", Json)
            .nn()
            .doc("{threshold} or {judge}: what was tried"),
        C::new("half", Text).nn().doc("train | sealed"),
        C::new("kappa", Real).nn(),
        C::new("kappa_lo", Real),
        C::new("kappa_hi", Real),
        C::new("n", Int32).nn(),
        C::new("evidence", Json).doc("the 2x2 table the kappa was computed from"),
        C::new("cost_usd", Real).doc("0 for a threshold: no judge was called"),
        C::new("created_at", Ts).nn(),
    ],
)
.doc(
    "One candidate reading of a judge scored against human labels on one half of a split. \
     Evidence only: no gate reads this table.",
)
.indexes(&[I::new("idx_judge_trials_split", "split_id, created_at")]);
