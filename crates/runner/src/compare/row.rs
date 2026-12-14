use lighttrack_core::Effort;

/// One target's leaderboard row. This was a nine-element tuple read positionally, which was already
/// past what a tuple can carry legibly; the cost–quality frontier needs three more per-target facts
/// (priced-ness, the tail latency, the judged-case count) that never reach the printed table, and
/// `row.3` for a pass rate stopped being reviewable at that size.
///
/// `effort` sits beside the label because it is part of *which target this is*, not a measurement
/// of it: two rows of one model at two efforts are the same model, and a reader who cannot see the
/// level cannot read the comparison the matrix was written to make.
pub(super) struct LeaderboardRow {
    pub(super) label: String,
    pub(super) effort: Option<Effort>,
    pub(super) mean: f64,
    pub(super) pass_rate: f64,
    pub(super) gen_cost: f64,
    pub(super) judge_cost: f64,
    /// Both percentiles, kept as measured. The rendered table has always printed `p50.unwrap_or(0)`
    /// and still does; the frontier gets the `None` instead, because a target whose latency was
    /// never recorded must not enter a minimised axis at zero.
    pub(super) p50: Option<u64>,
    pub(super) p95: Option<u64>,
    pub(super) errored: u32,
    /// Cells a spent seat kept from running. Beside `errored` and never inside it.
    pub(super) not_run: u32,
    pub(super) agreement: f64,
    /// Cases this target was actually judged on — the frontier's cost denominator. Targets judge
    /// different counts once errors and health-filtering have had their say, so run totals are not
    /// comparable across rows.
    pub(super) judged: u32,
    /// True when this target's own generations fell through to the price book and found no entry.
    pub(super) gen_unpriced: bool,
}
