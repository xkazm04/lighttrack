//! The fairness report, as text for a person and as `lighttrack-spec-fairness/1` for a file.

use anyhow::Result;
use serde_json::{json, Map, Value};

use lighttrack_core::{CaseFairness, FairnessBand, FairnessVerdict, PassRateInterval};

use super::{draw::RunFacts, is_partial, Measured};

pub(super) const SCHEMA: &str = "lighttrack-spec-fairness/1";

/// Printed under every table and stored in every report: the verdicts are the part people quote.
fn small_counts(trials: u32) -> String {
    format!(
        "Small counts are unstable. With {trials} trials per side one answer can move a verdict, so \
         read each as a reason to open the case, not as a finding about it. `rerun differs` is the \
         chance the same trials run again would give another verdict; the ranges are exact 95% \
         intervals on the pass rate."
    )
}

pub(super) fn text(band: &FairnessBand, m: &Measured, rows: &[CaseFairness]) -> String {
    let mut out = String::from("spec fairness");
    let src = &m.source;
    match src["spec"].as_str() {
        Some(spec) => {
            let side = |k: &str| {
                let of = |f: &str| src[k][f].as_str().unwrap_or_default().to_string();
                match (of("label"), of("model")) {
                    (l, m) if l == m => l,
                    (l, m) => format!("{l} ({m})"),
                }
            };
            out += &format!(
                ": {spec}\ntarget: {}\nreference: {}\n",
                side("target"),
                side("reference")
            );
            if let Some(j) = src["judge"].as_str() {
                out += &format!("judge: {j}\n");
            }
        }
        None => {
            out += &format!(
                ": recorded trials from {}\nno model was called, and the file does not say which \
                 models or judge made the trials\n",
                src["from_trials"].as_str().unwrap_or_default()
            )
        }
    }
    let n = band.trials;
    out += &format!(
        "trials per side: {n}; fair is {}-{} target passes and at least {} reference passes\n",
        band.target_min, band.target_max, band.reference_min
    );
    for w in &m.warnings {
        out += &format!("warning: {w}\n");
    }
    out += "\n";
    out += &table(rows);
    let odd: Vec<&CaseFairness> = rows
        .iter()
        .filter(|r| r.verdict != FairnessVerdict::Fair)
        .collect();
    if !odd.is_empty() {
        out += "\n";
    }
    for r in odd {
        out += &format!("{}: {}\n", r.trials.case, r.why);
    }
    out += "\n";
    let counted: Vec<String> = FairnessVerdict::ALL
        .into_iter()
        .map(|v| format!("{} {}", tally(rows, v), v.as_str()))
        .collect();
    out += &format!("{} case(s): {}\n", rows.len(), counted.join(", "));
    if let Some(run) = &m.run {
        out += &run_text(run);
    }
    if is_partial(rows) {
        out += "PARTIAL: at least one case has no verdict (exit 4)\n";
    }
    out += &small_counts(n);
    out += "\nReport only: no case was changed, dropped or graded.\n";
    out
}

fn run_text(run: &RunFacts) -> String {
    let mut out = String::new();
    for c in &run.crashed {
        out += &format!(
            "crashed, not counted: {} {} trial(s) of {}: {}\n",
            c.trials, c.side, c.case, c.error
        );
    }
    if let Some(why) = &run.stopped {
        out += &format!("stopped early: {why}\n");
    }
    out += &format!("spent: ${:.4}", run.paid_usd);
    if run.seat_usd > 0.0 {
        out += &format!(
            " + seat (list price) ${:.4}, not held to --max-cost",
            run.seat_usd
        );
    }
    if run.unpriced_calls > 0 {
        out += &format!(
            " + {} call(s) nobody could price, which --max-cost did not see",
            run.unpriced_calls
        );
    }
    out + "\n"
}

fn table(rows: &[CaseFairness]) -> String {
    let side = |passes: u32, trials: u32, i: &Option<PassRateInterval>| match i {
        Some(i) => format!(
            "{passes}/{trials} ({:.0}-{:.0}%)",
            i.lo * 100.0,
            i.hi * 100.0
        ),
        None => "0/0".to_string(),
    };
    let mut cells: Vec<[String; 5]> =
        vec![["case", "target", "reference", "verdict", "rerun differs"].map(String::from)];
    cells.extend(rows.iter().map(|r| {
        let t = &r.trials;
        [
            t.case.clone(),
            side(t.target_passes, t.target_trials, &r.target_interval),
            side(
                t.reference_passes,
                t.reference_trials,
                &r.reference_interval,
            ),
            r.verdict.as_str().to_string(),
            r.flip_chance
                .map_or("-".to_string(), |f| format!("{:.0}%", f * 100.0)),
        ]
    }));
    let width = |c: usize| cells.iter().map(|r| r[c].chars().count()).max();
    let widths: Vec<usize> = (0..5).map(|c| width(c).unwrap_or(0)).collect();
    let mut out = String::new();
    for r in &cells {
        let line: Vec<String> = r
            .iter()
            .zip(&widths)
            .map(|(cell, w)| format!("{cell:<w$}"))
            .collect();
        out += line.join("  ").trim_end();
        out += "\n";
    }
    out
}

fn tally(rows: &[CaseFairness], v: FairnessVerdict) -> usize {
    rows.iter().filter(|r| r.verdict == v).count()
}

pub(super) fn json(band: &FairnessBand, m: &Measured, rows: &[CaseFairness]) -> Result<Value> {
    let counts: Map<String, Value> = FairnessVerdict::ALL
        .into_iter()
        .map(|v| (v.as_str().to_string(), json!(tally(rows, v))))
        .collect();
    let mut out = json!({
        "schema": SCHEMA,
        "status": if is_partial(rows) { "partial" } else { "complete" },
        "source": m.source,
        "band": band,
        "counts": counts,
        "cases": serde_json::to_value(rows)?,
        "note": small_counts(band.trials),
    });
    if !m.warnings.is_empty() {
        out["warnings"] = json!(m.warnings);
    }
    let Some(run) = &m.run else {
        return Ok(out);
    };
    let usd = |x: f64| (x * 1e6).round() / 1e6;
    let mut spent = json!({ "paid_usd": usd(run.paid_usd) });
    if run.seat_usd > 0.0 {
        spent["seat_list_usd"] = json!(usd(run.seat_usd));
    }
    if run.unpriced_calls > 0 {
        spent["unpriced_calls"] = json!(run.unpriced_calls);
    }
    if let Some(max) = run.max_cost {
        spent["max_cost_usd"] = json!(max);
    }
    out["spent"] = spent;
    if let Some(why) = &run.stopped {
        out["stopped"] = json!(why);
    }
    if !run.crashed.is_empty() {
        out["crashed"] = run
            .crashed
            .iter()
            .map(
                |c| json!({ "case": c.case, "side": c.side, "trials": c.trials, "error": c.error }),
            )
            .collect();
    }
    Ok(out)
}
