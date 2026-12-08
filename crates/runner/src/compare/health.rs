use std::sync::atomic::{AtomicU32, Ordering};

/// How many consecutive generation failures open one target's breaker.
pub(super) const OPEN_AFTER_FAILURES: u32 = 3;

/// One breaker per target in the benchmark matrix, used as a **filter over the candidate set**
/// rather than as admission control over a single call. The matrix's candidates are interchangeable
/// only in the sense that any of them can be measured next; the breaker's verdict is therefore an
/// input to "should this cell be dispatched?", not a permission.
///
/// Identity is the target's index in the caller's list and pruning never removes a member — the
/// filter answers per index. A filter that compacted the list would renumber every target after the
/// pruned one, and the next verdict would land on a healthy target that inherited a sick one's
/// streak.
pub(crate) struct TargetHealth {
    consecutive: Vec<AtomicU32>,
    threshold: u32,
}

/// The filter's verdict for one target.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub(crate) enum Admit {
    /// Breaker closed — an ordinary attempt.
    Attempt,
    /// Breaker open, but so is every other target's: attempt anyway, and say so.
    Override,
    /// Breaker open while some other target still looks healthy: skip this cell.
    Filtered,
}

impl TargetHealth {
    pub(crate) fn new(n_targets: usize, threshold: u32) -> Self {
        TargetHealth {
            consecutive: (0..n_targets).map(|_| AtomicU32::new(0)).collect(),
            // A misconfigured `0` must not open every breaker on the first cell — the same reason
            // `crates/responder/src/breaker.rs:56-57` floors its permit count at one.
            threshold: threshold.max(1),
        }
    }

    fn is_open(&self, ti: usize) -> bool {
        self.consecutive
            .get(ti)
            .is_some_and(|c| c.load(Ordering::Relaxed) >= self.threshold)
    }

    /// Whether target `ti`'s next cell should be dispatched.
    ///
    /// **All open is not "no candidates".** A health hypothesis that indicts every target at once is
    /// the case where it is least likely to be exactly right and most expensive to obey: refusing on
    /// it turns a partial outage into a total one, and it also removes the only thing that could
    /// revise it, since the traffic that closes a breaker is traffic allowed through it. This is a
    /// set narrowed by *health*, so it fails open; a set narrowed by *permission* would fail closed.
    pub(crate) fn admit(&self, ti: usize) -> Admit {
        if !self.is_open(ti) {
            return Admit::Attempt;
        }
        if (0..self.consecutive.len()).all(|i| self.is_open(i)) {
            Admit::Override
        } else {
            Admit::Filtered
        }
    }

    /// Feed the breaker. Only **generation** failures count: a judge error or an unparseable verdict
    /// says nothing about whether this target is alive, and letting it trip the target's breaker
    /// would punish a healthy provider for the judge's bad hour.
    pub(crate) fn record(&self, ti: usize, generation_failed: bool) {
        if let Some(c) = self.consecutive.get(ti) {
            if generation_failed {
                c.fetch_add(1, Ordering::Relaxed);
            } else {
                // Closed by demonstrated success, not by the passage of time.
                c.store(0, Ordering::Relaxed);
            }
        }
    }
}
