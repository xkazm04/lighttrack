//! `get_benchmark_runs` (run-history leaderboard + mean-score trend), `list_benchmarks`, and
//! `check_benchmark_gate` (the CI-gate verdict badge).

use serde_json::Value;

use crate::md::{
    commafy, f, money, opt_f, opt_s, opt_u, pct, s, short_ts, sparkline, status_glyph, trunc, u,
    Align, Table,
};

/// The CI-gate verdict for a benchmark's latest finished run. Renders a one-line badge with the
/// supporting numbers so a pipeline log (or an agent) can read the pass/fail at a glance.
pub(crate) fn gate(v: &Value) -> Option<String> {
    let status = v.get("status")?.as_str()?;
    // The five verdicts the API emits (`crates/contract` `check_benchmark_gate` response). A
    // partial run is neither a pass nor a regression: its mean covers only the cases that ran, so
    // it wears a warning glyph and is pinned by test so a sixth verdict cannot fall through to the
    // bare-dot arm unnoticed.
    let (glyph, headline) = match status {
        "pass" => ("✅", "PASS"),
        "regressed" => ("❌", "REGRESSED"),
        "partial" => ("⚠️", "PARTIAL"),
        "no_baseline" => ("•", "NO BASELINE"),
        "no_runs" => ("•", "NO RUNS"),
        other => ("·", other),
    };
    let mean = opt_f(v, "mean")
        .map(|m| format!("{m:.3}"))
        .unwrap_or_else(|| "—".into());
    let baseline = opt_f(v, "baseline")
        .map(|b| format!("{b:.3}"))
        .unwrap_or_else(|| "—".into());
    let n = opt_u(v, "n")
        .map(|n| n.to_string())
        .unwrap_or_else(|| "—".into());
    let run = opt_s(v, "run_id").filter(|s| !s.is_empty()).unwrap_or("—");
    Some(format!(
        "### Gate {glyph} **{headline}**\n\n- mean **{mean}** vs baseline **{baseline}** (n={n})\n- run `{run}`"
    ))
}

pub(crate) fn runs(v: &Value) -> Option<String> {
    let rows = v.as_array()?;
    if rows.is_empty() {
        return Some("_No runs yet._".to_string());
    }
    let mut t = Table::new(&[
        ("When", Align::Left),
        ("Status", Align::Left),
        ("Mean", Align::Right),
        ("Pass%", Align::Right),
        ("Cost", Align::Right),
        ("p50", Align::Right),
        ("Tokens", Align::Right),
        ("Cases", Align::Right),
    ]);
    let mut means: Vec<f64> = Vec::new();
    for r in rows {
        let status = s(r, "status");
        // Track residue (M32): a targeted re-run measured a chosen subset. Its row says so, and
        // its mean stays out of the trend, which is a trend of whole runs.
        let targeted = targeted_cases(r);
        if let (Some(m), None) = (opt_f(r, "mean_score"), &targeted) {
            means.push(m);
        }
        let finished = s(r, "finished_at");
        let when = short_ts(if finished.is_empty() {
            s(r, "started_at")
        } else {
            finished
        });
        t.row(vec![
            when,
            match &targeted {
                Some(c) => format!("{} {status} · targeted (cases {c})", status_glyph(status)),
                None => format!("{} {status}", status_glyph(status)),
            },
            opt_f(r, "mean_score")
                .map(|m| format!("{m:.2}"))
                .unwrap_or_else(|| "—".into()),
            opt_f(r, "pass_rate").map(pct).unwrap_or_else(|| "—".into()),
            money(f(r, "cost_usd")),
            opt_u(r, "p50_latency_ms")
                .map(|m| format!("{m}ms"))
                .unwrap_or_else(|| "—".into()),
            opt_u(r, "total_tokens")
                .map(commafy)
                .unwrap_or_else(|| "—".into()),
            u(r, "n_cases").to_string(),
        ]);
    }
    let mut header = format!("**{} run(s)**", rows.len());
    if means.len() >= 2 {
        let mut trend = means.clone();
        trend.reverse();
        header.push_str(&format!(" · mean trend `{}`", sparkline(&trend)));
    }
    Some(format!("{header}\n\n{}", t.render()))
}

/// The cases a targeted re-run ran (`report.cases_run`), as `3, 7`; `None` for a whole run.
fn targeted_cases(run: &Value) -> Option<String> {
    let ran = run.get("report")?.get("cases_run")?.as_array()?;
    Some(
        ran.iter()
            .map(Value::to_string)
            .collect::<Vec<_>>()
            .join(", "),
    )
}

pub(crate) fn detail(v: &Value) -> Option<String> {
    let id = s(v, "id");
    if !v.is_object() || id.is_empty() {
        return None;
    }
    let cases = v
        .get("dataset")
        .and_then(Value::as_array)
        .map(|a| a.len())
        .unwrap_or(0);
    let mut out = format!("### Benchmark `{}`\n\n", s(v, "name"));
    out.push_str(&format!("- **Id:** {id}\n"));
    out.push_str(&format!("- **Judge:** {}\n", s(v, "judge_model")));
    let rubric = if !s(v, "rubric_id").is_empty() {
        format!("structured (`{}`)", s(v, "rubric_id"))
    } else {
        trunc(s(v, "rubric"), 80)
    };
    out.push_str(&format!("- **Rubric:** {rubric}\n"));
    let cases_cell = if cases > 0 {
        cases.to_string()
    } else if !s(v, "dataset_ref").is_empty() {
        format!("dataset ref `{}`", s(v, "dataset_ref"))
    } else {
        "0".into()
    };
    out.push_str(&format!("- **Cases:** {cases_cell}\n"));
    if let Some(b) = opt_f(v, "baseline_score") {
        out.push_str(&format!("- **Baseline:** {b:.2}\n"));
    }
    out.push_str(&format!(
        "- **Created:** {}\n",
        short_ts(s(v, "created_at"))
    ));
    Some(out)
}

pub(crate) fn list(v: &Value) -> Option<String> {
    let rows = v.as_array()?;
    if rows.is_empty() {
        return Some("_No benchmarks._".to_string());
    }
    let mut t = Table::new(&[
        ("Name", Align::Left),
        ("Judge", Align::Left),
        ("Cases", Align::Right),
        ("Baseline", Align::Right),
        ("Benchmark id", Align::Left),
    ]);
    for r in rows {
        let cases = r
            .get("dataset")
            .and_then(Value::as_array)
            .map(|a| a.len())
            .unwrap_or(0);
        let cases_cell = if cases > 0 {
            cases.to_string()
        } else if !s(r, "dataset_ref").is_empty() {
            "ref".into()
        } else {
            "0".into()
        };
        t.row(vec![
            trunc(s(r, "name"), 28),
            s(r, "judge_model").to_string(),
            cases_cell,
            opt_f(r, "baseline_score")
                .map(|b| format!("{b:.2}"))
                .unwrap_or_else(|| "—".into()),
            s(r, "id").to_string(),
        ]);
    }
    Some(t.render())
}

#[cfg(test)]
mod tests {
    use super::{gate, runs};
    use serde_json::json;

    /// A targeted re-run is named in its row, and its two-case mean is not a point on the trend.
    #[test]
    fn a_targeted_rerun_is_marked_and_kept_out_of_the_mean_trend() {
        let run = |mean: f64, report: serde_json::Value| {
            json!({ "status": "partial", "mean_score": mean, "n_cases": 2,
                    "started_at": "2026-12-14T00:00:00Z", "report": report })
        };
        let md = runs(&json!([
            run(
                0.1,
                json!({ "cases_run": [3, 7], "partial_reason": "cases" })
            ),
            run(0.9, json!({})),
        ]))
        .unwrap();
        assert!(md.contains("partial · targeted (cases 3, 7)"), "{md}");
        assert!(
            !md.contains("mean trend"),
            "one whole run is not a trend: {md}"
        );
        assert_eq!(md.matches("targeted").count(), 1, "{md}");
    }

    /// Every verdict the contract documents for `check_benchmark_gate` has a headline of its own;
    /// `partial` used to fall through to the anonymous arm and render as `· **partial**`.
    #[test]
    fn every_documented_gate_verdict_has_its_own_headline() {
        for (status, headline) in [
            ("pass", "PASS"),
            ("regressed", "REGRESSED"),
            ("partial", "PARTIAL"),
            ("no_baseline", "NO BASELINE"),
            ("no_runs", "NO RUNS"),
        ] {
            let md = gate(&json!({ "status": status, "mean": 0.5, "n": 3 })).unwrap();
            assert!(md.contains(&format!("**{headline}**")), "{status}: {md}");
            assert!(!md.starts_with("### Gate ·"), "{status} fell through: {md}");
        }
    }
}
