//! `get_benchmark_corrected`: each target's judged pass rate beside what the labels support.

use serde_json::Value;

use crate::md::{opt_f, opt_u, s, Align, Table};

fn rate(v: Option<f64>) -> String {
    v.map_or_else(|| "—".into(), |x| format!("{:.1}%", x * 100.0))
}

fn signed(v: Option<f64>) -> String {
    v.map_or_else(|| "—".into(), |x| format!("{:+.1} pts", x * 100.0))
}

/// What a row's status means for the reader, in the words the row cannot carry itself.
fn gloss(status: &str) -> &'static str {
    match status {
        "insufficient_labels" => "too few labels on this target to correct its rate",
        "stratum_unlabelled" => {
            "no label on one side of the judge's verdict, so the judge is unchecked there"
        }
        _ => "",
    }
}

pub(crate) fn report(v: &Value) -> Option<String> {
    let rows = v.get("targets")?.as_array()?;
    let mut t = Table::new(&[
        ("Target", Align::Left),
        ("Judged", Align::Right),
        ("Labels", Align::Right),
        ("Corrected", Align::Right),
        ("95% interval", Align::Left),
        ("Status", Align::Left),
    ]);
    let mut notes: Vec<String> = Vec::new();
    for r in rows {
        let (target, status) = (s(r, "target"), s(r, "status"));
        let interval = match (opt_f(r, "lo"), opt_f(r, "hi")) {
            (Some(lo), Some(hi)) => format!("{:.1}% to {:.1}%", lo * 100.0, hi * 100.0),
            _ => "—".into(),
        };
        t.row(vec![
            target.to_string(),
            rate(opt_f(r, "judged_rate")),
            format!(
                "{} of {}",
                opt_u(r, "n_labels").unwrap_or(0),
                opt_u(r, "n_cells").unwrap_or(0)
            ),
            rate(opt_f(r, "corrected_rate")),
            interval,
            status.to_string(),
        ]);
        if let Some(more) = r.get("more_labels_for") {
            notes.push(format!(
                "- `{target}`: about {} more labels would bring the interval inside ±{:.0} pts",
                opt_u(more, "labels").unwrap_or(0),
                opt_f(more, "half_width").unwrap_or(0.0) * 100.0
            ));
        } else if !gloss(status).is_empty() {
            notes.push(format!("- `{target}`: {}", gloss(status)));
        }
    }
    let mut out = format!(
        "### Corrected pass rate\n\nThe judged rate is the judge's. The corrected rate is what the \
         human labels on these cells support (under {} labels on a target: no correction). No \
         gate reads it.\n\n{}",
        opt_u(v, "min_labels").unwrap_or(10),
        t.render()
    );
    if !notes.is_empty() {
        out.push_str(&format!("\n\n{}", notes.join("\n")));
    }
    if let Some(b) = v.get("baseline") {
        let mut t = Table::new(&[
            ("Target", Align::Left),
            ("Judged Δ", Align::Right),
            ("Label Δ", Align::Right),
            ("Cases", Align::Right),
            ("z", Align::Right),
            ("p", Align::Right),
            ("Source", Align::Left),
        ]);
        for r in b.get("paired").and_then(Value::as_array)? {
            t.row(vec![
                s(r, "target").to_string(),
                signed(opt_f(r, "judged_delta")),
                signed(opt_f(r, "mean_delta")),
                opt_u(r, "n").unwrap_or(0).to_string(),
                opt_f(r, "z").map_or_else(|| "—".into(), |z| format!("{z:.2}")),
                opt_f(r, "p").map_or_else(|| "—".into(), |p| format!("{p:.3}")),
                match s(r, "status") {
                    "insufficient_pairs" => "label (too few cases to test)".to_string(),
                    _ => s(r, "source").to_string(),
                },
            ]);
        }
        out.push_str(&format!(
            "\n\n**Against `{}`**, paired on the cases a person labelled for both:\n\n{}",
            s(b, "target"),
            t.render()
        ));
    }
    if v.get("labels_truncated").and_then(Value::as_bool) == Some(true) {
        out.push_str("\n\n_The label read hit its cap: rows may use fewer labels than exist._");
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_row_shows_both_rates_the_interval_and_what_would_narrow_it() {
        let v = json!({
            "min_labels": 10,
            "targets": [
                { "target": "claude/haiku@low", "run_id": "r1", "n_cells": 36, "n_labels": 12,
                  "judged_rate": 0.75, "corrected_rate": 0.6, "lo": 0.41, "hi": 0.79,
                  "status": "ok", "more_labels_for": { "half_width": 0.05, "labels": 24 } },
                { "target": "claude/opus@low", "run_id": "r2", "n_cells": 36, "n_labels": 4,
                  "judged_rate": 0.889, "status": "insufficient_labels" },
            ],
            "baseline": { "target": "claude/opus@low", "paired": [
                { "target": "claude/haiku@low", "source": "label", "n": 36,
                  "judged_delta": -0.139, "mean_delta": -0.222, "z": -3.162, "p": 0.0016 } ] },
        });
        let md = report(&v).expect("rendered");
        assert!(md.contains("75.0%") && md.contains("60.0%"), "{md}");
        assert!(md.contains("41.0% to 79.0%"), "{md}");
        assert!(md.contains("12 of 36"), "{md}");
        assert!(
            md.contains("about 24 more labels would bring the interval inside ±5 pts"),
            "{md}"
        );
        assert!(
            md.contains("insufficient_labels") && md.contains("too few labels"),
            "{md}"
        );
        assert!(
            md.contains("-22.2 pts") && md.contains("-3.16") && md.contains("label"),
            "{md}"
        );
    }

    #[test]
    fn a_body_with_no_targets_is_not_this_shape() {
        assert!(report(&json!({ "error": "x" })).is_none());
    }
}
