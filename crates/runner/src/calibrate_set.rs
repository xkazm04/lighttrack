//! The judging core of a calibration: every item (and every `--repeat` run) through the judge,
//! paired with its human score. Shared by one-shot `calibrate` and the watch-mode drift sentinel.

use std::sync::atomic::{AtomicBool, Ordering};

use lighttrack_core::{agreement, CalibrationItem, ModelPriceRow, Rubric};
use lighttrack_engine::{names_spent_quota, EngineConfig};

use crate::calibrate::Calibrated;
use crate::calibrate_judge::judge_item;
use crate::calibrate_repeat::ItemRuns;
use crate::util::{parallel_map, short};

/// Judge every item (up to `jobs` concurrency) and fold the per-item results — in file order, so κ is
/// identical at any `jobs` — into an [`Agreement`]. With `repeat > 1` every item is judged that many
/// times, independently; κ is still measured on the FIRST run, so it is the κ a run without
/// `--repeat` would give, and the other runs only feed the flip count. When `verbose`, prints the
/// one-shot CLI view (the header, the per-item table, and the summary block); the watch sentinel
/// passes `false` and prints its own compact per-cycle line instead.
#[allow(clippy::too_many_arguments)]
pub(crate) fn judge_set(
    engine: &EngineConfig,
    jp: &str,
    jm: &str,
    rubric: &Option<Rubric>,
    rubric_text: Option<&str>,
    items: &[CalibrationItem],
    threshold: f64,
    kappa_bar: f64,
    samples: u32,
    repeat: u32,
    jobs: usize,
    prices: &[ModelPriceRow],
    verbose: bool,
) -> Calibrated {
    let reps = repeat.max(1) as usize;
    if verbose {
        println!(
            "calibrating {} item(s) — judge={jp}/{jm}, threshold={threshold:.2}, \u{3ba}-bar={kappa_bar:.2}{}",
            items.len(),
            rubric.as_ref().map(|r| format!(", rubric={}", r.name)).unwrap_or_default(),
        );
        if reps > 1 {
            // Said before the first call: --repeat multiplies the judge bill by N.
            println!(
                "  judging {} items x {reps} = {} calls (\u{3ba} from run 1; runs 2..{reps} measure flips)",
                items.len(),
                items.len() * reps
            );
        }
        println!(
            "  {:<10}  {:>6}  {:>6}  {:>7}  {:<5}",
            "item", "human", "judge", "delta", "agree"
        );
    }

    // A spent seat refuses every later call the same way, so the first refusal stops the rest:
    // hammering it costs the quota window nothing it has left and the operator a log of identical
    // failures.
    let spent = AtomicBool::new(false);
    let flat = parallel_map(items.len() * reps, jobs, |k| {
        if spent.load(Ordering::Relaxed) {
            return Err(anyhow::anyhow!("not judged: the judge's seat is spent"));
        }
        let r = judge_item(
            engine,
            jp,
            jm,
            rubric,
            rubric_text,
            &items[k / reps],
            samples,
            prices,
        );
        if let Err(e) = &r {
            if names_spent_quota(&format!("{e:#}")) {
                spent.store(true, Ordering::Relaxed);
            }
        }
        r
    });
    let seat_spent = spent.into_inner();
    let mut runs: Vec<ItemRuns> = items.iter().map(|_| Vec::with_capacity(reps)).collect();
    for (k, r) in flat.into_iter().enumerate() {
        runs[k / reps].push(r.map_err(|e| format!("{e:#}")));
    }

    let mut pairs: Vec<(f64, f64)> = Vec::new();
    let cost: f64 = runs.iter().flatten().flatten().map(|j| j.cost).sum();
    let mut skipped = 0u32;
    for (i, (it, item_runs)) in items.iter().zip(&runs).enumerate() {
        let judge_score = match &item_runs[0] {
            Ok(j) => j.overall,
            // A phantom 0.0 here would poison kappa/MAE; drop the item from the calibration set.
            Err(e) => {
                eprintln!("  item #{} skipped — judge call failed: {e}", i + 1);
                skipped += 1;
                continue;
            }
        };
        pairs.push((it.human_score, judge_score));
        if verbose {
            let agree = (it.human_score >= threshold) == (judge_score >= threshold);
            let label = it
                .note
                .as_deref()
                .map(|s| short(s).to_string())
                .unwrap_or_else(|| format!("#{}", i + 1));
            println!(
                "  {:<10}  {:>6.2}  {:>6.2}  {:>+7.2}  {:<5}",
                label,
                it.human_score,
                judge_score,
                judge_score - it.human_score,
                if agree { "ok" } else { "MISS" },
            );
        }
    }

    let a = agreement(&pairs, threshold, kappa_bar);
    let repeated = (reps > 1)
        .then(|| crate::calibrate_repeat::measure(&runs, reps as u32, threshold, rubric.as_ref()));
    if verbose {
        crate::calibrate_report::print_summary(&a, cost, skipped, kappa_bar);
        if let Some(r) = &repeated {
            r.print();
        }
    }
    Calibrated {
        agreement: a,
        cost,
        skipped,
        seat_spent,
        runs,
        repeat: repeated,
    }
}
