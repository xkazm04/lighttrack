//! `calibrate`: measure judge↔human agreement on a labeled set so a rubric can be *trusted* before
//! it's used for gating. Judge-only — the outputs are given and the judge re-scores them, then we
//! compare to the human labels (Cohen's κ + correlation). See docs/BENCHMARK_FRAMEWORK.md §3.
//!
//! The judging core (`judge_set`) is shared with the watch-mode drift sentinel (`calibrate_watch`),
//! so a one-shot run and a scheduled cycle compute κ identically. Judging one item lives in
//! `calibrate_judge`, `--repeat` in `calibrate_repeat`, the best rule with no model in
//! `calibrate_baseline`, the per-item report rows in `calibrate_report`.

use std::fs;

use anyhow::{bail, Context, Result};

use lighttrack_core::{Agreement, CalibrationItem, ModelPriceRow, Rubric};
use lighttrack_engine::{parse_judge_spec, EngineConfig};

use crate::calibrate_baseline;
use crate::calibrate_repeat::{ItemRuns, RepeatReport};
use crate::cli::Cli;
use crate::http::get;

/// Outcome of judging a calibration set: the agreement metrics plus judge cost and skip count.
pub(crate) struct Calibrated {
    pub(crate) agreement: Agreement,
    /// Every run's judge cost, repeats included.
    pub(crate) cost: f64,
    pub(crate) skipped: u32,
    /// The judge's seat ran out part-way: the calls after it were not made, so the measurement
    /// covers a subset nobody chose and must not be recorded as the judge's trust.
    pub(crate) seat_spent: bool,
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

    let c = crate::calibrate_set::judge_set(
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

    // Over a set cut short by a spent seat it would describe the same unchosen subset κ does.
    let baseline = (!c.seat_spent)
        .then(|| calibrate_baseline::measure(items, &c.runs, rubric.as_ref(), threshold))
        .flatten();
    if let Some(m) = baseline
        .as_ref()
        .and_then(|b| calibrate_baseline::message(b, rubric.as_ref()))
    {
        println!("  {m}");
    }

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
        baseline: baseline.clone(),
    };
    let reserved = crate::calibrate_watch::reserved_rubric(&jp, &jm);
    // An undefined κ (no pairs, or one class on a side) is "measured nothing": nothing is posted
    // and the process ends in the unverified lane, never as a certified or failed judge.
    let unverified = c.agreement.cohen_kappa.is_none();
    if c.seat_spent {
        eprintln!(
            "the judge's seat is spent: calls stopped at the first refusal, so nothing is recorded \
             (a trust record over whichever items happened to finish would describe no chosen set)"
        );
    } else if let Some(kappa) = c.agreement.cohen_kappa {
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
        if let Some(b) = &baseline {
            report["baseline"] = calibrate_baseline::json(b, rubric.as_ref());
        }
        fs::write(p, serde_json::to_string_pretty(&report)?)
            .with_context(|| format!("writing {p}"))?;
        println!("wrote report to {p}");
    }
    if c.seat_spent {
        bail!("calibration incomplete: the judge's seat is spent; rerun when it resets");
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
