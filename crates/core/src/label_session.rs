//! A label session: one sitting in which a person labels a fixed queue of a comparison's cells.
//!
//! `lt labels add` writes one opinion at a time and leaves the question of *which* cells to label
//! to whoever is typing. That is where a calibration goes wrong before any statistic is computed:
//! a person labels the cells they find interesting, stops when κ looks good, and reads the judge's
//! verdict first. A session closes all three doors.
//!
//! - The **server owns the queue**: sampled once, half from the cells the judge failed and half
//!   from those it passed, spread across cases, in an order pinned at creation
//!   ([`crate::label_queue`]).
//! - It is **blind** unless asked otherwise: the next-item payload carries no verdict, score or
//!   reasoning, and the order does not reveal the stratum. A non-blind session never certifies.
//! - **Partial evidence never certifies**: a calibration is written when the whole queue is
//!   answered, or when the judge provably cannot clear the bar (an `untrusted` record). Stopping
//!   early while κ looks good writes nothing.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::calibration_record::{CalibrationRecord, JudgeTrustVerdict};
use crate::kappa_interval::{Strata, Table, TrustInterval};

/// Cells a session asks about when the caller names no budget.
pub const DEFAULT_SESSION_BUDGET: u32 = 40;
/// The largest queue one session may hold: one sitting, and one bounded JSON column.
pub const MAX_SESSION_BUDGET: u32 = 400;

/// Why a session stopped before its queue was answered.
pub const STOP_FUTILE: &str = "futile";
/// Why a session that could have certified did not.
pub const REASON_NOT_BLIND: &str = "not_blind";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SessionStatus {
    /// Answers are still accepted.
    Open,
    /// The whole queue was answered and the result was computed.
    Finished,
    /// Stopped early for a recorded reason (`stop_reason`).
    Stopped,
}

impl SessionStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            SessionStatus::Open => "open",
            SessionStatus::Finished => "finished",
            SessionStatus::Stopped => "stopped",
        }
    }

    /// A stored column back to the enum. Anything unknown reads as `open`: the weaker state, which
    /// certifies nothing.
    pub fn parse(s: &str) -> Self {
        match s {
            "finished" => SessionStatus::Finished,
            "stopped" => SessionStatus::Stopped,
            _ => SessionStatus::Open,
        }
    }
}

/// Which side of the judge's own verdict a cell is on. Derived from the verdict's pass flag when
/// needed; never stored on a label and never sent to a blind labeler.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stratum {
    JudgeFail,
    JudgePass,
}

impl Stratum {
    pub fn of(judge_pass: bool) -> Self {
        if judge_pass {
            Stratum::JudgePass
        } else {
            Stratum::JudgeFail
        }
    }
}

/// One cell of the queue: the verdict to label and the case it was given on. The stratum is
/// deliberately absent, so a stored queue read back by a client reveals nothing about the judge.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct QueueItem {
    pub score_id: String,
    /// `"<benchmark_id>:<case_index>"` ([`crate::case_key::case_key`]).
    pub case_key: String,
}

/// Cells of the comparison that could not be asked about, by reason.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
pub struct SessionExcluded {
    /// The verdict carries no candidate text (`--no-store-answers`, or a mode that stores none).
    pub no_candidate: u32,
    /// The cell already has a label of its own.
    pub already_labelled: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct LabelSession {
    #[serde(default = "crate::new_id")]
    pub id: String,
    #[serde(default)]
    pub project_id: String,
    pub benchmark_id: String,
    /// The comparison whose cells are being labelled.
    pub matrix_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rubric_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rubric_version: Option<u32>,
    /// The judge whose verdicts are measured, as a canonical `provider/model` key.
    pub judge: String,
    /// One rubric dimension, or `None` for the overall verdict (the one a gate reads).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dimension: Option<String>,
    /// The pass line both sides are read at: the rubric's own for the overall verdict.
    pub threshold: f64,
    pub labeler: String,
    pub blind: bool,
    pub budget: u32,
    /// The eligible cells the queue was sampled from, by the judge's own verdict. What the sample
    /// is reweighted to.
    pub strata: Strata,
    pub excluded: SessionExcluded,
    /// The cells to label, in the order they are asked.
    pub queue: Vec<QueueItem>,
    pub status: SessionStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop_reason: Option<String>,
    /// The calibration this session wrote, when it wrote one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub calibration_id: Option<String>,
    #[serde(default = "Utc::now")]
    pub created_at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<DateTime<Utc>>,
}

/// How a session ends: the only fields that change after creation.
#[derive(Debug, Clone, PartialEq)]
pub struct SessionEnd {
    pub status: SessionStatus,
    pub stop_reason: Option<String>,
    pub calibration_id: Option<String>,
    pub finished_at: DateTime<Utc>,
}

/// What the labeler should do next.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "step", rename_all = "snake_case")]
pub enum NextStep {
    /// The interval is entirely on one side of the bar.
    Decided,
    /// The interval straddles the bar; about `labels_to_decide` more labels would settle it.
    Undecided {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        labels_to_decide: Option<u32>,
    },
    /// This judge will not clear the bar by labelling.
    Stop,
    /// Items are still unanswered; nothing was certified.
    Continue,
}

/// What a session measured, as `finish` and the session read report it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LabelSessionResult {
    pub answered: u32,
    pub remaining: u32,
    /// The population-weighted 2×2 table, when both strata that have cells have an answer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub table: Option<Table>,
    /// κ reweighted to the population.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kappa: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interval: Option<TrustInterval>,
    pub kappa_bar: f64,
    /// Whether a calibration was written by this session (now or on an earlier `finish`).
    pub recorded: bool,
    /// Why nothing was written, when nothing was: `not_blind`, `unanswered`, `unmeasurable`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_recorded: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub calibration: Option<CalibrationRecord>,
    /// The verdict a gate reads for this rubric and judge after this call.
    pub trust: JudgeTrustVerdict,
    pub next: NextStep,
    /// Labels the early stop saved, when the session stopped as futile.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub labels_saved: Option<u32>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unknown_status_reads_as_open_which_certifies_nothing() {
        for s in [
            SessionStatus::Open,
            SessionStatus::Finished,
            SessionStatus::Stopped,
        ] {
            assert_eq!(SessionStatus::parse(s.as_str()), s);
        }
        assert_eq!(SessionStatus::parse("archived"), SessionStatus::Open);
    }

    /// The stored queue is what a client can read back; it must not carry the judge's side.
    #[test]
    fn a_queue_item_does_not_name_its_stratum() {
        let item = QueueItem {
            score_id: "s1".into(),
            case_key: "b:3".into(),
        };
        let json = serde_json::to_value(&item).expect("json");
        let keys: Vec<&String> = json.as_object().expect("object").keys().collect();
        assert_eq!(keys, ["case_key", "score_id"]);
    }
}
