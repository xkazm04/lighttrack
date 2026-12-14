use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use lighttrack_engine::{FailureClass, Refusal};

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
    /// How many of the latest consecutive failures were [`FailureClass::Terminal`]. A breaker opened
    /// by those is not a health hypothesis — see [`TargetHealth::admit`].
    terminal: Vec<AtomicU32>,
    threshold: u32,
    /// Per-target latch for the two failure classes that are not evidence about health: see [`Latch`].
    latched: Vec<Mutex<Option<Latch>>>,
}

/// Why a target stopped being dispatched without its breaker having anything to do with it.
///
/// These are the failure classes the engine's classifier says carry no health information: a
/// refused configuration cannot succeed on the next case any more than on this one, and a spent
/// seat has already outlived the engine's retry ladder. Counting either toward the breaker printed
/// "the provider was unavailable" for a target that was never going to run (an unsupported effort,
/// a missing key) or whose quota was gone — a different fact, with a different fix.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Latch {
    /// The configuration cannot run. Latched on first sight.
    Refused { kind: Refusal, detail: String },
    /// The seat or quota is spent; `wait` is the delay the provider stated, when it stated one.
    Exhausted {
        wait: Option<Duration>,
        detail: String,
    },
}

impl Latch {
    /// The latch a failure of this class sets, or `None` for the classes that are health evidence.
    pub(crate) fn of(class: &FailureClass, detail: &str) -> Option<Latch> {
        match class {
            FailureClass::Refused(kind) => Some(Latch::Refused {
                kind: *kind,
                detail: detail.to_string(),
            }),
            FailureClass::Exhausted { wait } => Some(Latch::Exhausted {
                wait: *wait,
                detail: detail.to_string(),
            }),
            FailureClass::Transient | FailureClass::Terminal => None,
        }
    }
}

/// The filter's verdict for one target.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub(crate) enum Admit {
    /// Breaker closed — an ordinary attempt.
    Attempt,
    /// Breaker open on ill health, and no other target is a candidate: attempt anyway, and say so.
    Override,
    /// Breaker open while some other target still looks healthy: skip this cell.
    Filtered,
}

impl TargetHealth {
    pub(crate) fn new(n_targets: usize, threshold: u32) -> Self {
        TargetHealth {
            consecutive: (0..n_targets).map(|_| AtomicU32::new(0)).collect(),
            terminal: (0..n_targets).map(|_| AtomicU32::new(0)).collect(),
            // A misconfigured `0` must not open every breaker on the first cell — the same reason
            // `crates/responder/src/breaker.rs:56-57` floors its permit count at one.
            threshold: threshold.max(1),
            latched: (0..n_targets).map(|_| Mutex::new(None)).collect(),
        }
    }

    fn is_open(&self, ti: usize) -> bool {
        self.consecutive
            .get(ti)
            .is_some_and(|c| c.load(Ordering::Relaxed) >= self.threshold)
    }

    /// The breaker opened on a run of failures that were all [`FailureClass::Terminal`]: the request
    /// or its answer is the problem, and the next case will fail the same way.
    fn is_stuck(&self, ti: usize) -> bool {
        self.terminal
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
    ///
    /// The override is for a *hypothesis*, so it is not extended to a breaker opened by terminal
    /// failures: a run of rejected requests or unparseable answers is not ill health that more
    /// traffic could disprove, and overriding it was how a single-target run kept dispatching every
    /// doomed cell. Nor does a latched target count as a candidate that "still looks healthy": it
    /// will never be dispatched again, so it must not filter the only targets that could be.
    pub(crate) fn admit(&self, ti: usize) -> Admit {
        if !self.is_open(ti) {
            return Admit::Attempt;
        }
        if self.is_stuck(ti) {
            return Admit::Filtered;
        }
        let no_other_candidate = (0..self.consecutive.len())
            .filter(|&i| i != ti)
            .all(|i| self.is_open(i) || self.latched(i).is_some());
        if no_other_candidate {
            Admit::Override
        } else {
            Admit::Filtered
        }
    }

    /// Whether target `ti` was latched by a refusal or an exhausted seat. Deliberately outside
    /// [`TargetHealth::admit`]: the empty-set rule exists because refusing on a health hypothesis
    /// can be wrong, and a refusal is not a hypothesis — attempting it again is a certain failure.
    pub(crate) fn latched(&self, ti: usize) -> Option<Latch> {
        self.latched
            .get(ti)
            .and_then(|m| m.lock().ok())
            .and_then(|g| g.clone())
    }

    /// Record a failed generation by class: a latch for refused/exhausted (first one wins, so the
    /// reported reason is the one seen first), a breaker strike for the rest.
    pub(crate) fn record_failure(&self, ti: usize, class: &FailureClass, detail: &str) {
        match Latch::of(class, detail) {
            Some(l) => {
                if let Some(Ok(mut g)) = self.latched.get(ti).map(|m| m.lock()) {
                    g.get_or_insert(l);
                }
            }
            None => {
                if let Some(c) = self.terminal.get(ti) {
                    if *class == FailureClass::Terminal {
                        c.fetch_add(1, Ordering::Relaxed);
                    } else {
                        c.store(0, Ordering::Relaxed);
                    }
                }
                self.record(ti, true)
            }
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
                if let Some(t) = self.terminal.get(ti) {
                    t.store(0, Ordering::Relaxed);
                }
            }
        }
    }
}
