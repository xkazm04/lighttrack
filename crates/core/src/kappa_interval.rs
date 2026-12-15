//! Cohen's κ with an interval, for labels that were sampled rather than exhaustive.
//!
//! Two corrections to the bare κ a calibration used to print.
//!
//! **Reweighting.** A label sprint draws half its queue from the cells the judge failed, because
//! that is where the human-fail class lives and the trust rule needs ten of each. The sample is
//! then nothing like the population (26 judge-fail cells in 144 on the recorded run, 20 in 40 in a
//! sprint), and κ computed on the raw sample is κ of a population that does not exist. Each pair
//! is weighted by its stratum's population share over its stratum's sample count, which restores
//! the population's 2×2 table.
//!
//! **Resampling by case.** Four targets answer each case, and their verdicts on one case are
//! correlated: a hard issue fools the judge on all four. Treating 144 pairs as independent gives an
//! interval of [0.41, 0.73] on the recorded run; resampling whole cases gives [0.36, 0.79]. The
//! bootstrap here draws **clusters** (cases) with replacement and reweights inside each resample.
//!
//! Deterministic by construction: the generator is seeded from the sorted subject ids, so the same
//! pairs give the same interval on any machine, with no clock and no OS randomness.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Bootstrap resamples at sprint sizes.
pub const RESAMPLES: usize = 2000;
/// Above this many pairs the resample count is scaled down, so a compute over the 10,000-verdict
/// cap stays bounded. Never below [`MIN_RESAMPLES`].
pub const FULL_RESAMPLE_PAIRS: usize = 2000;
pub const MIN_RESAMPLES: usize = 200;
/// How the interval was made, as it is reported.
pub const METHOD: &str = "bootstrap_by_case";

/// One labelled verdict, reduced to what agreement needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IntervalPair {
    /// The labelled subject (`score:<id>`, or an event id). Seeds the generator.
    pub subject: String,
    /// What is resampled together: the case the verdict was given on.
    pub cluster: String,
    pub human_pass: bool,
    pub judge_pass: bool,
}

/// The population the labelled pairs were sampled from, split by the judge's own verdict.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
pub struct Strata {
    pub judge_fail: u32,
    pub judge_pass: u32,
}

impl Strata {
    pub fn total(&self) -> u32 {
        self.judge_fail + self.judge_pass
    }
}

/// The judge-by-human 2×2 table, in (possibly weighted) pairs. Printed judge-first:
/// `pass_pass / pass_fail / fail_pass / fail_fail`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct Table {
    /// Judge pass, human pass.
    pub pass_pass: f64,
    /// Judge pass, human fail: a false pass.
    pub pass_fail: f64,
    /// Judge fail, human pass: a false fail.
    pub fail_pass: f64,
    /// Judge fail, human fail.
    pub fail_fail: f64,
}

impl Table {
    pub fn total(&self) -> f64 {
        self.pass_pass + self.pass_fail + self.fail_pass + self.fail_fail
    }

    pub(crate) fn plus(&self, o: &Table) -> Table {
        Table {
            pass_pass: self.pass_pass + o.pass_pass,
            pass_fail: self.pass_fail + o.pass_fail,
            fail_pass: self.fail_pass + o.fail_pass,
            fail_fail: self.fail_fail + o.fail_fail,
        }
    }

    /// Cohen's κ. `None` when undefined: nothing measured, or one class on either side, which is
    /// the same rule [`crate::calibration::degenerate_reason`] applies to a stored calibration.
    pub fn kappa(&self) -> Option<f64> {
        let n = self.total();
        if n <= 0.0 {
            return None;
        }
        let observed = (self.pass_pass + self.fail_fail) / n;
        let judge_pass = (self.pass_pass + self.pass_fail) / n;
        let human_pass = (self.pass_pass + self.fail_pass) / n;
        let one_class = |p: f64| !(1e-12..=1.0 - 1e-12).contains(&p);
        if one_class(judge_pass) || one_class(human_pass) {
            return None;
        }
        let expected = judge_pass * human_pass + (1.0 - judge_pass) * (1.0 - human_pass);
        Some((observed - expected) / (1.0 - expected))
    }
}

/// Raw counts as `[judge fail][human fail], …` so a resample can be reweighted without revisiting
/// its pairs.
#[derive(Clone, Copy, Default)]
pub(crate) struct Counts {
    pp: f64,
    pf: f64,
    fp: f64,
    ff: f64,
}

impl Counts {
    pub(crate) fn add(&mut self, judge_pass: bool, human_pass: bool) {
        match (judge_pass, human_pass) {
            (true, true) => self.pp += 1.0,
            (true, false) => self.pf += 1.0,
            (false, true) => self.fp += 1.0,
            (false, false) => self.ff += 1.0,
        }
    }

    pub(crate) fn merge(&mut self, k: &Counts) {
        self.pp += k.pp;
        self.pf += k.pf;
        self.fp += k.fp;
        self.ff += k.ff;
    }

    /// What each pair the judge passed, and each it failed, stands for. With `strata`, each judge
    /// stratum is scaled to its population size; `None` when a stratum that has cells has no
    /// labelled pair to speak for it. Only meaningful on the judge's own counts.
    pub(crate) fn weights(&self, strata: Option<&Strata>) -> Option<(f64, f64)> {
        let (n_pass, n_fail) = (self.pp + self.pf, self.fp + self.ff);
        match strata {
            None => Some((1.0, 1.0)),
            Some(s) => {
                let w = |population: u32, sampled: f64| match (population, sampled > 0.0) {
                    (0, _) => Some(0.0),
                    (_, false) => None,
                    (p, true) => Some(p as f64 / sampled),
                };
                Some((w(s.judge_pass, n_pass)?, w(s.judge_fail, n_fail)?))
            }
        }
    }

    /// These counts scaled by one weight, as a table another can be added to.
    pub(crate) fn scaled(&self, w: f64) -> Table {
        Table {
            pass_pass: self.pp * w,
            pass_fail: self.pf * w,
            fail_pass: self.fp * w,
            fail_fail: self.ff * w,
        }
    }

    /// The table these counts estimate: plain, or each judge stratum at its population size.
    pub(crate) fn table(&self, strata: Option<&Strata>) -> Option<Table> {
        let (w_pass, w_fail) = self.weights(strata)?;
        Some(Table {
            pass_pass: self.pp * w_pass,
            pass_fail: self.pf * w_pass,
            fail_pass: self.fp * w_fail,
            fail_fail: self.ff * w_fail,
        })
    }
}

/// The table the pairs estimate: plain counts, or population-weighted when `strata` is given.
pub fn table(pairs: &[IntervalPair], strata: Option<&Strata>) -> Option<Table> {
    let mut c = Counts::default();
    pairs.iter().for_each(|p| c.add(p.judge_pass, p.human_pass));
    c.table(strata)
}

/// κ of the pairs, reweighted to the population when `strata` is given.
pub fn kappa(pairs: &[IntervalPair], strata: Option<&Strata>) -> Option<f64> {
    table(pairs, strata)?.kappa()
}

/// SplitMix64: small, fast, and identical everywhere.
pub(crate) struct SplitMix64(pub(crate) u64);

impl SplitMix64 {
    /// A generator seeded from the SHA-256 of `parts`, each terminated so `["ab","c"]` and
    /// `["a","bc"]` differ.
    pub(crate) fn seeded<'a>(parts: impl IntoIterator<Item = &'a str>) -> Self {
        let mut h = Sha256::new();
        for part in parts {
            h.update(part.as_bytes());
            h.update([0u8]);
        }
        let d = h.finalize();
        SplitMix64(u64::from_be_bytes([
            d[0], d[1], d[2], d[3], d[4], d[5], d[6], d[7],
        ]))
    }

    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Uniform in `0..n` (`n > 0`), by multiply-shift.
    pub(crate) fn below(&mut self, n: usize) -> usize {
        ((self.next() as u128 * n as u128) >> 64) as usize
    }
}

fn seed_of(pairs: &[IntervalPair]) -> u64 {
    let mut ids: Vec<&str> = pairs.iter().map(|p| p.subject.as_str()).collect();
    ids.sort_unstable();
    SplitMix64::seeded(ids).0
}

/// How many resamples a set of this size gets.
pub fn resamples_for(pairs: usize) -> usize {
    if pairs <= FULL_RESAMPLE_PAIRS {
        return RESAMPLES;
    }
    (RESAMPLES * FULL_RESAMPLE_PAIRS / pairs).max(MIN_RESAMPLES)
}

/// The 95% percentile interval of κ under a bootstrap of whole clusters.
///
/// `None` when there is nothing to resample (fewer than two clusters), or when most resamples have
/// an undefined κ: an interval built from the few that happened to be defined would describe them
/// and not the judge.
pub fn bootstrap_interval(pairs: &[IntervalPair], strata: Option<&Strata>) -> Option<(f64, f64)> {
    let mut clusters: BTreeMap<&str, Counts> = BTreeMap::new();
    for p in pairs {
        clusters
            .entry(p.cluster.as_str())
            .or_default()
            .add(p.judge_pass, p.human_pass);
    }
    let clusters: Vec<Counts> = clusters.into_values().collect();
    if clusters.len() < 2 {
        return None;
    }
    let mut rng = SplitMix64(seed_of(pairs));
    let rounds = resamples_for(pairs.len());
    let mut kappas: Vec<f64> = Vec::with_capacity(rounds);
    for _ in 0..rounds {
        let mut c = Counts::default();
        for _ in 0..clusters.len() {
            c.merge(&clusters[rng.below(clusters.len())]);
        }
        if let Some(k) = c.table(strata).and_then(|t| t.kappa()) {
            kappas.push(k);
        }
    }
    if kappas.len() * 2 < rounds {
        return None;
    }
    kappas.sort_by(f64::total_cmp);
    Some((quantile(&kappas, 0.025), quantile(&kappas, 0.975)))
}

/// Linear-interpolated quantile of a sorted, non-empty slice.
pub(crate) fn quantile(sorted: &[f64], q: f64) -> f64 {
    let pos = q * (sorted.len() - 1) as f64;
    let (lo, hi) = (pos.floor() as usize, pos.ceil() as usize);
    sorted[lo] + (sorted[hi] - sorted[lo]) * (pos - lo as f64)
}

/// Which side of the bar the interval is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Decided {
    /// The whole interval clears the bar.
    Trusted,
    /// The whole interval is below the bar.
    Untrusted,
    /// The interval straddles the bar: more labels could move the verdict either way.
    Undecided,
}

impl Decided {
    pub fn as_str(self) -> &'static str {
        match self {
            Decided::Trusted => "trusted",
            Decided::Untrusted => "untrusted",
            Decided::Undecided => "undecided",
        }
    }
}

/// The interval a trust verdict carries beside its three-valued answer. It qualifies the verdict
/// and never changes it: the trust rule reads the point κ, as before.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TrustInterval {
    pub lo: f64,
    pub hi: f64,
    pub decided: Decided,
    /// About how many more labels would put the interval on one side of the bar, assuming κ stays
    /// where it is and the width shrinks with √n. Absent when decided, or when κ sits on the bar.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub labels_to_decide: Option<u32>,
    pub method: String,
}

/// The most labels a forecast names. Beyond this the answer is "not by labelling".
pub const MAX_LABELS_TO_DECIDE: u32 = 100_000;

impl TrustInterval {
    /// The interval `[lo, hi]` around `kappa` over `n` pairs, read against `bar`.
    pub fn new(kappa: f64, lo: f64, hi: f64, n: u32, bar: f64) -> TrustInterval {
        let decided = if lo >= bar {
            Decided::Trusted
        } else if hi < bar {
            Decided::Untrusted
        } else {
            Decided::Undecided
        };
        let labels_to_decide = (decided == Decided::Undecided)
            .then(|| labels_to_decide(kappa, lo, hi, n, bar))
            .flatten();
        TrustInterval {
            lo,
            hi,
            decided,
            labels_to_decide,
            method: METHOD.to_string(),
        }
    }
}

/// About how many more labels would decide an interval that straddles `bar`. The half-width on the
/// bar's side has to shrink to the gap between κ and the bar; width goes with `1/√n`.
pub fn labels_to_decide(kappa: f64, lo: f64, hi: f64, n: u32, bar: f64) -> Option<u32> {
    let gap = (kappa - bar).abs();
    let side = if kappa >= bar { kappa - lo } else { hi - kappa };
    if gap < 1e-6 || side <= gap || n == 0 {
        return None;
    }
    let needed = n as f64 * (side / gap).powi(2);
    let extra = (needed - n as f64).ceil();
    Some(if extra >= MAX_LABELS_TO_DECIDE as f64 {
        MAX_LABELS_TO_DECIDE
    } else {
        (extra as u32).max(1)
    })
}

#[cfg(test)]
#[path = "kappa_interval_tests.rs"]
mod tests;
