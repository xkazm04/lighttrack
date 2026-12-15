//! What `calibrate` reports: the printed summary block, and the `--report` JSON's per-item rows -
//! one per item, so the report shows *which* items the judge disagreed with people on, and a second
//! judge's per-item verdicts can be replayed (`lt demo`).

use serde_json::{json, Map, Value};

use lighttrack_core::{trust_blockers, Agreement, CalibrationEvidence, CalibrationItem};

use crate::calibrate_repeat::ItemRuns;

/// One row per item, in input order. Score fields come from the FIRST run (the one κ is measured
/// on); `runs` lists every run's overall only when `--repeat` was given.
pub(crate) fn item_rows(
    items: &[CalibrationItem],
    runs: &[ItemRuns],
    threshold: f64,
    repeated: bool,
) -> Vec<Value> {
    items
        .iter()
        .zip(runs)
        .enumerate()
        .map(|(i, (it, item_runs))| {
            let mut row = Map::new();
            row.insert("index".into(), json!(i));
            if let Some(n) = &it.note {
                row.insert("note".into(), json!(n));
            }
            row.insert("human".into(), json!(it.human_score));
            match item_runs.first() {
                Some(Ok(j)) => {
                    row.insert("judge".into(), json!(j.overall));
                    row.insert("pass".into(), json!(j.overall >= threshold));
                    if !j.dims.is_empty() {
                        let dims: Map<String, Value> =
                            j.dims.iter().map(|(k, v)| (k.clone(), json!(v))).collect();
                        row.insert("dimensions".into(), Value::Object(dims));
                    }
                    if let Some(r) = &j.reasoning {
                        row.insert("reasoning".into(), json!(r));
                    }
                }
                Some(Err(e)) => {
                    row.insert("error".into(), json!(e));
                }
                None => {
                    row.insert("error".into(), json!("not judged"));
                }
            }
            if repeated {
                let all: Vec<Value> = item_runs
                    .iter()
                    .map(|r| r.as_ref().map_or(Value::Null, |j| json!(j.overall)))
                    .collect();
                row.insert("runs".into(), Value::Array(all));
            }
            Value::Object(row)
        })
        .collect()
}

/// The verdict as one line. Not trusted can be the bar, the sample size or the class balance, so
/// it names which, rather than printing "kappa < bar" over a kappa that cleared it.
pub(crate) fn verdict_line(a: &Agreement) -> String {
    match (a.cohen_kappa, &a.degenerate) {
        (Some(k), _) if a.trusted => format!("TRUSTED (\u{3ba} {k:.3} >= bar {:.2})", a.kappa_bar),
        (Some(k), _) => {
            let ev = CalibrationEvidence::from_counts(a.n as u32, a.human_pass, a.judge_pass);
            let why = trust_blockers(a.n as u32, Some(k), a.kappa_bar, Some(&ev));
            let why = if why.is_empty() {
                format!("bar {:.2}", a.kappa_bar)
            } else {
                why.join("; ")
            };
            format!("NOT TRUSTED (\u{3ba} {k:.3}; {why})")
        }
        (None, reason) => format!(
            "UNVERIFIED - {} (nothing recorded)",
            reason.as_deref().unwrap_or("kappa is undefined")
        ),
    }
}

/// Print the one-shot summary block (agreement line, rates, verdict, bias note).
pub(crate) fn print_summary(a: &Agreement, cost: f64, skipped: u32, kappa_bar: f64) {
    if skipped > 0 {
        println!("  note: {skipped} item(s) skipped — the judge call failed (see above).");
    }
    let kappa = a
        .cohen_kappa
        .map_or_else(|| "undefined".to_string(), |k| format!("{k:.3}"));
    println!(
        "\nagreement (n={}):  \u{3ba}={kappa}  pearson={:.3}  MAE={:.3}  RMSE={:.3}  bias={:+.3}",
        a.n, a.pearson, a.mae, a.rmse, a.bias,
    );
    println!(
        "  agreement_rate={:.0}%  human_pass={:.0}%  judge_pass={:.0}%  judge_cost=${cost:.5}",
        a.agreement_rate * 100.0,
        a.human_pass_rate * 100.0,
        a.judge_pass_rate * 100.0,
    );
    println!("  verdict: {}", verdict_line(a));
    if kappa_bar < a.kappa_bar {
        println!(
            "  note: --kappa-bar {kappa_bar:.2} is below the {:.2} floor; the floor was applied.",
            a.kappa_bar
        );
    }
    if a.bias.abs() > 0.1 {
        println!(
            "  note: judge is {} than humans by {:.2} on average \u{2014} consider tightening the rubric.",
            if a.bias > 0.0 { "more generous" } else { "harsher" },
            a.bias.abs(),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::calibrate_judge::Judged;

    fn item(note: Option<&str>, human: f64) -> CalibrationItem {
        CalibrationItem {
            input: "q".into(),
            output: "a".into(),
            context: None,
            expected: None,
            human_score: human,
            note: note.map(str::to_string),
        }
    }

    fn ok(overall: f64, dims: &[(&str, Option<f64>)], why: Option<&str>) -> Result<Judged, String> {
        Ok(Judged {
            overall,
            cost: 0.0,
            dims: dims.iter().map(|(k, v)| (k.to_string(), *v)).collect(),
            reasoning: why.map(str::to_string),
        })
    }

    #[test]
    fn one_row_per_item_from_the_first_run() {
        let items = [item(Some("case a"), 0.9), item(None, 0.2)];
        let runs: Vec<ItemRuns> = vec![
            vec![ok(
                0.8,
                &[("routing", Some(0.8))],
                Some("routing: right SIG"),
            )],
            vec![Err("judge output unparseable".into())],
        ];
        let rows = item_rows(&items, &runs, 0.7, false);
        assert_eq!(rows.len(), 2);
        assert_eq!(
            rows[0],
            json!({
                "index": 0, "note": "case a", "human": 0.9, "judge": 0.8, "pass": true,
                "dimensions": {"routing": 0.8}, "reasoning": "routing: right SIG"
            })
        );
        // A failed call carries its error and no score fields; absent note/reasoning are omitted.
        assert_eq!(
            rows[1],
            json!({"index": 1, "human": 0.2, "error": "judge output unparseable"})
        );
    }

    #[test]
    fn repeat_adds_every_runs_score_and_keeps_the_first_as_the_verdict() {
        let items = [item(None, 0.9)];
        let runs: Vec<ItemRuns> = vec![vec![
            ok(0.75, &[], None),
            Err("timeout".into()),
            ok(0.6, &[], None),
        ]];
        let rows = item_rows(&items, &runs, 0.7, true);
        assert_eq!(rows[0]["judge"], 0.75);
        assert_eq!(rows[0]["pass"], true);
        assert_eq!(rows[0]["runs"], json!([0.75, null, 0.6]));
        assert!(rows[0].get("dimensions").is_none(), "freeform: no map");
        // Without --repeat there is no `runs` key at all.
        let single = item_rows(&items, &runs, 0.7, false);
        assert!(single[0].get("runs").is_none());
    }

    #[test]
    fn an_untrusted_verdict_names_its_blocker_not_a_bar_the_kappa_cleared() {
        // Lab #2: kappa 0.667 over 6 pairs printed "kappa 0.667 < bar 0.60".
        let pairs = [
            (1.0, 0.9),
            (1.0, 0.8),
            (0.0, 0.1),
            (1.0, 0.9),
            (0.0, 0.9),
            (0.0, 0.2),
        ];
        let a = lighttrack_core::agreement(&pairs, 0.5, 0.6);
        let line = super::verdict_line(&a);
        assert!(line.starts_with("NOT TRUSTED"), "{line}");
        assert!(line.contains("insufficient_n"), "{line}");
        assert!(!line.contains(" < bar 0.60"), "{line}");
    }
}
