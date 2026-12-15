//! `calibrate --repeat N`: the judge against itself.
//!
//! Agreement is judge-vs-human and drift is judge-now-vs-then; repeatability is judge-vs-itself.
//! Every item is judged N times with everything held identical, and an item **flips** when its
//! binarized verdict is not the same in every run. That share is the floor below which any κ
//! difference between two judges (or two rubric versions) is noise. Measured per dimension as well
//! as for the overall verdict: a judge steady on the overall can still coin-flip one dimension.
//!
//! κ itself stays on the FIRST run's verdicts, so `--repeat` never changes the κ a user would get
//! without it.

use anyhow::{bail, Result};
use serde_json::{json, Value};

use lighttrack_core::{Repeatability, Rubric};

use crate::calibrate_judge::Judged;

/// Every run of one item, in run order: the judge's result, or why the call failed.
pub(crate) type ItemRuns = Vec<std::result::Result<Judged, String>>;

/// Flip arithmetic over one verdict (the overall, or one dimension).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct Flips {
    pub(crate) repeats: u32,
    /// Items with a score in every run.
    pub(crate) items: u32,
    pub(crate) flipped: u32,
    /// Items with no score in some run (a failed judge call, or a voided dimension). Counted apart:
    /// a missing verdict is neither a flip nor a steady one.
    pub(crate) excluded: u32,
}

impl Flips {
    pub(crate) fn rate(&self) -> Option<f64> {
        (self.items > 0).then(|| f64::from(self.flipped) / f64::from(self.items))
    }

    /// The wire shape for a record's evidence; `None` when no item was measured in every run.
    pub(crate) fn repeatability(&self) -> Option<Repeatability> {
        Some(Repeatability {
            repeats: self.repeats,
            items: self.items,
            flipped: self.flipped,
            flip_rate: self.rate()?,
        })
    }

    pub(crate) fn line(&self) -> String {
        let mut s = match self.rate() {
            Some(r) => format!(
                "repeatability: {}/{} items flipped ({:.0}%) over {} runs",
                self.flipped,
                self.items,
                r * 100.0,
                self.repeats
            ),
            None => format!(
                "repeatability: no item was scored in all {} runs",
                self.repeats
            ),
        };
        if self.excluded > 0 {
            s.push_str(&format!("  excluded: {}", self.excluded));
        }
        s
    }

    fn json(&self) -> Value {
        json!({
            "repeats": self.repeats, "items": self.items, "flipped": self.flipped,
            "flip_rate": self.rate(), "excluded": self.excluded,
        })
    }
}

/// Pure: `runs[item][run]` is that run's score (`None` = no score). An item flips when its verdict
/// binarized at `threshold` differs across its runs; an item missing a score in any run, or with
/// fewer than `repeats` runs, is excluded.
pub(crate) fn flips(runs: &[Vec<Option<f64>>], repeats: u32, threshold: f64) -> Flips {
    let mut f = Flips {
        repeats,
        ..Default::default()
    };
    for item in runs {
        let scores: Option<Vec<f64>> = item.iter().copied().collect();
        match scores {
            Some(s) if s.len() == repeats as usize && !s.is_empty() => {
                f.items += 1;
                let first = s[0] >= threshold;
                if s.iter().any(|v| (*v >= threshold) != first) {
                    f.flipped += 1;
                }
            }
            _ => f.excluded += 1,
        }
    }
    f
}

/// The overall verdict's flips and each model-judged dimension's.
pub(crate) struct RepeatReport {
    pub(crate) overall: Flips,
    pub(crate) dimensions: Vec<(String, Flips)>,
}

impl RepeatReport {
    pub(crate) fn print(&self) {
        println!("  {}", self.overall.line());
        for (k, f) in &self.dimensions {
            println!("    {k}: {}", f.line());
        }
    }

    pub(crate) fn json(&self) -> Value {
        let dims: serde_json::Map<String, Value> = self
            .dimensions
            .iter()
            .map(|(k, f)| (k.clone(), f.json()))
            .collect();
        json!({ "overall": self.overall.json(), "dimensions": dims })
    }
}

/// Measure every run of every item. Mechanical dimensions are left out: they are scored by code
/// and cannot flip, so a 0% beside them would describe nothing about the judge.
pub(crate) fn measure(
    runs: &[ItemRuns],
    repeats: u32,
    threshold: f64,
    rubric: Option<&Rubric>,
) -> RepeatReport {
    let overall: Vec<Vec<Option<f64>>> = runs
        .iter()
        .map(|item| {
            item.iter()
                .map(|r| r.as_ref().ok().map(|j| j.overall))
                .collect()
        })
        .collect();
    let dims = rubric
        .map(|r| {
            r.dimensions
                .iter()
                .filter(|d| !d.kind.is_mechanical())
                .map(|d| {
                    let per: Vec<Vec<Option<f64>>> = runs
                        .iter()
                        .map(|item| item.iter().map(|r| dim_score(r, &d.key)).collect())
                        .collect();
                    (d.key.clone(), flips(&per, repeats, threshold))
                })
                .collect()
        })
        .unwrap_or_default();
    RepeatReport {
        overall: flips(&overall, repeats, threshold),
        dimensions: dims,
    }
}

fn dim_score(run: &std::result::Result<Judged, String>, key: &str) -> Option<f64> {
    let j = run.as_ref().ok()?;
    j.dims.iter().find(|(k, _)| k == key).and_then(|(_, v)| *v)
}

/// Refuse `--repeat` where it would measure something else or be silently dropped.
pub(crate) fn refuse_incompatible(
    repeat: Option<u32>,
    samples: u32,
    compare_batch: Option<usize>,
    watch: bool,
    via_queue: bool,
) -> Result<()> {
    let Some(n) = repeat else { return Ok(()) };
    if samples > 1 {
        bail!(
            "--repeat {n} with --samples {samples}: each run would be an average of {samples} draws, \
             which hides the very disagreement --repeat measures - a different instrument. Drop \
             --samples (or set it to 1)"
        );
    }
    if compare_batch.is_some() {
        bail!("--repeat cannot be combined with --compare-batch: it measures a paired difference, not one verdict per item");
    }
    if watch {
        bail!("--repeat is a one-shot measurement; it is not supported with --watch / --once (it would multiply every cycle's cost by {n})");
    }
    if via_queue {
        bail!("--repeat is not carried by --via-queue yet; run it here");
    }
    Ok(())
}

#[cfg(test)]
mod tests;
