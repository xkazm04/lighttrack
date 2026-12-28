//! Which traces a `propose` run reads, and in what order.
//!
//! Two sources, because each has a blind spot. Traces already known to have failed are where the
//! modes are, but they only re-find what a judge or an error status can see. The random slice is
//! drawn from every settled trace without looking at how it went, and is the only way a failure
//! nobody flagged can get onto the list.

use std::collections::HashSet;

use super::saved::digest;

/// What reading a trace showed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Look {
    /// It could not be read, or stored no input or output.
    Nothing,
    Readable {
        failed_verdict: bool,
    },
}

/// A settled trace, before anything of it was fetched.
pub(crate) struct Candidate {
    pub(crate) trace_id: String,
    pub(crate) error: bool,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Chosen {
    pub(crate) random: usize,
    pub(crate) failing: usize,
    /// In reading order.
    pub(crate) trace_ids: Vec<String>,
}

/// Choose at most `max` traces from `window` (newest first). The random slice is filled first and
/// never told which traces failed; `look` is asked about as few traces as that needs.
pub(crate) fn choose(
    window: &[Candidate],
    max: usize,
    random_share: f64,
    mut look: impl FnMut(&str) -> Look,
) -> Chosen {
    let slots = ((max as f64) * random_share).round() as usize;
    let mut by_hash: Vec<&Candidate> = window.iter().collect();
    by_hash.sort_by_cached_key(|c| digest(&["slice", &c.trace_id]));
    let random: Vec<&str> = by_hash
        .into_iter()
        .map(|c| c.trace_id.as_str())
        .filter(|id| look(id) != Look::Nothing)
        .take(slots)
        .collect();
    let taken: HashSet<&str> = random.iter().copied().collect();
    let failing: Vec<&str> = window
        .iter()
        .filter(|c| !taken.contains(c.trace_id.as_str()))
        .filter(|c| match look(&c.trace_id) {
            Look::Nothing => false,
            Look::Readable { failed_verdict } => c.error || failed_verdict,
        })
        .map(|c| c.trace_id.as_str())
        .take(max - slots.min(max))
        .collect();
    Chosen {
        random: random.len(),
        failing: failing.len(),
        trace_ids: reading_order(random.into_iter().chain(failing)),
    }
}

/// A stable shuffle. The two sources are mixed so that a run which stops early has read both.
pub(crate) fn reading_order<'a>(ids: impl Iterator<Item = &'a str>) -> Vec<String> {
    let mut out: Vec<String> = ids.map(str::to_string).collect();
    out.sort_by_cached_key(|id| digest(&["order", id]));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window(n: usize) -> Vec<Candidate> {
        (0..n)
            .map(|i| Candidate {
                trace_id: format!("t{i}"),
                error: i % 10 == 0,
            })
            .collect()
    }

    const CLEAN: Look = Look::Readable {
        failed_verdict: false,
    };
    const FAILED: Look = Look::Readable {
        failed_verdict: true,
    };

    #[test]
    fn the_random_slice_does_not_depend_on_which_traces_failed() {
        let w = window(200);
        // With no slot left for failing traces, only the slice is chosen.
        let a = choose(&w, 20, 1.0, |_| CLEAN);
        let b = choose(&w, 20, 1.0, |_| FAILED);
        assert_eq!(a, b);
        assert_eq!((a.random, a.failing), (20, 0));
    }

    #[test]
    fn the_rest_is_errors_and_failed_verdicts_only_and_never_exceeds_the_limit() {
        let w = window(200);
        let judged_bad = |id: &str| if id == "t7" { FAILED } else { CLEAN };
        let c = choose(&w, 30, 0.3, judged_bad);
        assert_eq!(c.random, 9);
        assert!(c.failing <= 21 && c.failing >= 18, "{c:?}");
        assert_eq!(c.trace_ids.len(), c.random + c.failing);
        assert!(c.trace_ids.contains(&"t7".to_string()));
        let distinct: HashSet<_> = c.trace_ids.iter().collect();
        assert_eq!(distinct.len(), c.trace_ids.len());
    }

    #[test]
    fn traces_with_nothing_to_read_take_no_slot() {
        let w = window(50);
        let c = choose(&w, 10, 0.5, |id| {
            if id.ends_with('0') {
                Look::Nothing
            } else {
                CLEAN
            }
        });
        assert_eq!(
            (c.random, c.failing),
            (5, 0),
            "every error trace here is unreadable"
        );
        assert!(choose(&w, 10, 0.3, |_| Look::Nothing).trace_ids.is_empty());
    }
}
