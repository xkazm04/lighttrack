use std::collections::BTreeSet;

use lighttrack_core::Effort;

use super::row::LeaderboardRow;
use crate::stats::{CaseScore, CaseSpend};

/// What accumulates across targets while the per-target loop runs, and is read once at the end by
/// the cross-target summary.
pub(super) struct MatrixAcc {
    pub(super) rows: Vec<LeaderboardRow>,
    /// Per-target verdicts vs the benchmark baseline, rolled up into one honest run-level status.
    pub(super) statuses: Vec<String>,
    /// Per-target case scores, kept so the leaderboard's "best" claim can be tested — paired, on the
    /// cases both targets were scored on — instead of asserted by argmax. Case-identified, because
    /// these vectors are compacted past each target's errored cells.
    pub(super) per_target: Vec<(String, f64, Vec<CaseScore>)>,
    /// Every unpriced model seen anywhere in the matrix, so the run-level output can say the totals
    /// are undercounted instead of hiding it in each target's nested `price_warnings` array.
    pub(super) all_price_warnings: BTreeSet<String>,
    /// Did ANY target score less than the whole dataset because the run stopped early? A budget halt
    /// and a cancellation are run-level; a health filter is per target, and one pruned target is
    /// enough to make the matrix a non-random subset. The frontier's recommendation is withheld on
    /// any of the three.
    pub(super) any_skipped: bool,
    /// The effort ladder, filled as each target finishes: `(label, group key, display model, level,
    /// per-case spend)`. Only model targets that declared a level take part.
    pub(super) ladder: Vec<(String, String, String, Effort, Vec<CaseSpend>)>,
    /// The ids of the per-target runs whose report-back landed, in target order: what the stored
    /// matrix verdict points at.
    pub(super) run_ids: Vec<String>,
}
