//! `calibrate`: measure judge↔human agreement on a labeled set so a rubric can be *trusted* before
//! it's used for gating. Judge-only — the outputs are given and the judge re-scores them, then we
//! compare to the human labels (Cohen's κ + correlation). See docs/BENCHMARK_FRAMEWORK.md §3.
//!
//! The judging core (`judge_set`) is shared with the watch-mode drift sentinel (`calibrate_watch`),
//! so a one-shot run and a scheduled cycle compute κ identically. Judging one item lives in
//! `calibrate_judge`, `--repeat` in `calibrate_repeat`, the per-item report rows in
//! `calibrate_report`.

use std::fs;

use anyhow::{bail, Context, Result};

use lighttrack_core::{agreement, Agreement, CalibrationItem, ModelPriceRow, Rubric};
use lighttrack_engine::{parse_judge_spec, EngineConfig};

use crate::calibrate_judge::judge_item;
use crate::calibrate_repeat::{ItemRuns, RepeatReport};
use crate::cli::Cli;
use crate::http::get;
use crate::util::{parallel_map, short};

/// Outcome of judging a calibration set: the agreement metrics plus judge cost and skip count.
pub(crate) struct Calibrated {
    pub(crate) agreement: Agreement,
    /// Every run's judge cost, repeats included.
    pub(crate) cost: f64,
    pub(crate) skipped: u32,
    /// Every item's runs, in input order (one run unless `--repeat`).
    pub(crate) runs: Vec<ItemRuns>,
    /// The judge against itself, when `--repeat` asked for it.
    pub(crate) repeat: Option<RepeatReport>,
}

/// Where a calibration set came from — and, when it came from a stored dataset, which one, so the
/// recorded [`CalibrationRecord`](lighttrack_core::CalibrationRecord) can say what it measured.
pub(crate) struct CalibrationSet {
    pub(crate) items: Vec<CalibrationItem>,
    pub(crate) dataset_id: Option<String>,
    /// A human-readable name for the source, for messages.
    pub(crate) source: String,
}

/// Load the set from exactly one source. Refusing "both" and "neither" here rather than picking a
/// winner: two sources are two different answers to *what was measured*, on a record that claims to
/// describe one set.
pub(crate) fn load_set(
    cli: &Cli,
    http: &reqwest::blocking::Client,
    file: Option<&str>,
    dataset: Option<&str>,
) -> Result<CalibrationSet> {
    match (file, dataset) {
        (Some(f), None) => Ok(CalibrationSet {
            items: crate::calibrate_items::load_items(f)?,
            dataset_id: None,
            source: f.to_string(),
        }),
        (None, Some(d)) => {
            let (items, unlabelled) = crate::labels::from_dataset(cli, http, d)?;
            if unlabelled > 0 {
                // Said out loud, never folded in: an ungraded case scored 0.0 would manufacture a
                // judge regression out of an incomplete labelling pass.
                eprintln!(
                    "dataset {d}: {unlabelled} item(s) have no human label (or no stored output) \
                     and were skipped — κ is measured over the {} that do",
                    items.len()
                );
            }
            Ok(CalibrationSet {
                items,
                dataset_id: Some(d.to_string()),
                source: format!("dataset {d}"),
            })
        }
        (Some(_), Some(_)) => bail!("give either --file or --dataset, not both"),
        (None, None) => bail!(
            "one of --file or --dataset is required (prefer --dataset: a set on one machine's \
             disk cannot be listed, re-used or attributed)"
        ),
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn calibrate(
    cli: &Cli,
    http: &reqwest::blocking::Client,
    engine: &EngineConfig,
    set: &CalibrationSet,
    rubric_text: Option<&str>,
    rubric_id: Option<&str>,
    threshold: f64,
    kappa_bar: f64,
    samples: u32,
    repeat: Option<u32>,
    report_path: Option<&str>,
    jobs: usize,
) -> Result<()> {
    let (items, file) = (&set.items, set.source.as_str());
    if items.is_empty() {
        bail!("no calibration items in {file}");
    }
    let rubric = resolve_rubric(cli, http, rubric_id)?;
    if rubric.is_none() && rubric_text.is_none() {
        bail!("provide --rubric \"<criteria>\" or --rubric-id <id>");
    }

    let (jp, jm) = parse_judge_spec(&engine.model);
    let prices: Vec<ModelPriceRow> = crate::bench::fetch_prices(cli, http);

    let c = judge_set(
        engine,
        &jp,
        &jm,
        &rubric,
        rubric_text,
        items,
        threshold,
        kappa_bar,
        samples,
        repeat.unwrap_or(1),
        jobs,
        &prices,
        true,
    );

    // Record the measurement, so `GET /v1/judges/trust` and both promotion gates can read it. This
    // is what turns a one-shot calibration from a number on somebody's terminal into the fact a
    // gate consults. Best-effort and *loud*: the measurement is already printed and correct, so an
    // unreachable API must not throw it away — but it must not be silent either, because a gate
    // that then reports `unknown` would otherwise be inexplicable.
    let judge = format!("{jp}/{jm}");
    let measured = crate::calibration_post::Measured {
        // A structured rubric names its project, and its calibration belongs there. Without one
        // (freeform criteria) the API derives the project from the key, which an admin key -
        // dev mode included - cannot answer, so the record would be refused.
        project: record_project(rubric.as_ref()),
        rubric_id: rubric_id.or(rubric.as_ref().map(|r| r.id.as_str())),
        judge: &judge,
        dataset_id: set.dataset_id.as_deref(),
        cost: c.cost,
        // Only the overall record is posted from here, so only the overall floor is evidence;
        // per-dimension flips are printed and written to --report.
        repeatability: c.repeat.as_ref().and_then(|r| r.overall.repeatability()),
    };
    let reserved = crate::calibrate_watch::reserved_rubric(&jp, &jm);
    // An undefined κ (no pairs, or one class on a side) is "measured nothing": nothing is posted
    // and the process ends in the unverified lane, never as a certified or failed judge.
    let unverified = c.agreement.cohen_kappa.is_none();
    if let Some(kappa) = c.agreement.cohen_kappa {
        if let Err(e) =
            crate::calibration_post::persist(cli, http, &measured, &c.agreement, &reserved)
        {
            eprintln!(
                "warning: measured \u{3ba}={kappa:.3} but could not record it ({e}) - \
                 `GET /v1/judges/trust` will still answer `unknown` for {judge}",
            );
        }
    }

    if let Some(p) = report_path {
        let mut report = serde_json::json!({
            "file": file,
            "judge": format!("{jp}/{jm}"),
            "rubric": rubric.as_ref().map(|r| r.name.clone()),
            "samples": samples,
            "agreement": c.agreement,
            "judge_cost_usd": c.cost,
            "items": crate::calibrate_report::item_rows(items, &c.runs, threshold, repeat.is_some()),
        });
        if let (Some(n), Some(r)) = (repeat, &c.repeat) {
            report["repeat"] = serde_json::json!(n);
            report["repeatability"] = r.json();
        }
        fs::write(p, serde_json::to_string_pretty(&report)?)
            .with_context(|| format!("writing {p}"))?;
        println!("wrote report to {p}");
    }
    if unverified {
        use std::io::Write;
        let _ = std::io::stdout().flush();
        std::process::exit(crate::calibrate_watch::UNVERIFIED_EXIT);
    }
    Ok(())
}

/// The project a calibration of `rubric` is recorded under: the rubric's own, when it has one.
fn record_project(rubric: Option<&Rubric>) -> Option<&str> {
    rubric
        .map(|r| r.project_id.as_str())
        .filter(|p| !p.is_empty())
}

/// Fetch the structured rubric (if an id was given). A structured rubric takes precedence over
/// freeform criteria text; `None` means "use the freeform `--rubric` text".
pub(crate) fn resolve_rubric(
    cli: &Cli,
    http: &reqwest::blocking::Client,
    rubric_id: Option<&str>,
) -> Result<Option<Rubric>> {
    match rubric_id {
        Some(id) => Ok(Some(get(cli, http, &format!("/v1/rubrics/{id}"))?)),
        None => Ok(None),
    }
}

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

    let flat = parallel_map(items.len() * reps, jobs, |k| {
        judge_item(
            engine,
            jp,
            jm,
            rubric,
            rubric_text,
            &items[k / reps],
            samples,
            prices,
        )
    });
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
                eprintln!("  item #{} skipped — judge output unparseable: {e}", i + 1);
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
        runs,
        repeat: repeated,
    }
}

#[cfg(test)]
mod tests {
    use super::record_project;
    use lighttrack_core::Rubric;

    #[test]
    fn a_calibration_is_recorded_under_its_rubrics_project() {
        let mut r: Rubric =
            serde_json::from_value(serde_json::json!({"name": "r", "dimensions": []}))
                .expect("rubric");
        assert_eq!(
            record_project(Some(&r)),
            None,
            "no project: let the key decide"
        );
        r.project_id = "lab".into();
        assert_eq!(record_project(Some(&r)), Some("lab"));
        assert_eq!(record_project(None), None, "freeform criteria");
    }
}
