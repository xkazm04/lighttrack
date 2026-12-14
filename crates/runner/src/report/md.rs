//! The gate report as a pull-request comment. Rendered from the JSON report alone, so the comment
//! and the machine-readable file can never disagree about what was decided.

use serde_json::Value;

/// The sticky-comment marker a workflow finds its previous comment by. Must be the first line.
pub(crate) const MARKER_PREFIX: &str = "<!-- lighttrack-eval-gate:";

/// The badge for a decision. A green check is earned only by `passed` on a run that is not partial.
pub(crate) fn badge(verdict: &str, partial: bool) -> &'static str {
    match verdict {
        "passed" if !partial => "✅ PASSED",
        "regressed" => "❌ REGRESSED",
        "errored" => "⛔ ERRORED",
        _ => "⚠️ UNVERIFIED",
    }
}

/// The sticky-comment marker for one gate: per benchmark name, so a PR that runs two specs keeps
/// two comments instead of each run overwriting the other. `--` would end the HTML comment early,
/// so it is folded away.
pub(crate) fn marker_for(name: &str) -> String {
    format!("{MARKER_PREFIX}{} -->", name.replace("--", "-"))
}

/// Render a `lighttrack-gate-report/1` value as Markdown.
pub(crate) fn render(r: &Value) -> String {
    let d = &r["decision"];
    let partial = r["partial"].as_bool().unwrap_or(false);
    let name = r["benchmark"]["name"].as_str().unwrap_or("benchmark");
    let mut out = vec![
        marker_for(name),
        format!(
            "## {} — {}",
            badge(d["verdict"].as_str().unwrap_or(""), partial),
            name
        ),
        String::new(),
        d["reason"].as_str().unwrap_or("").to_string(),
    ];
    if let Some(ran) = r["cases_run"].as_array() {
        let list: Vec<String> = ran.iter().map(Value::to_string).collect();
        out.push(String::new());
        out.push(format!(
            "**Targeted re-run** — only case(s) {} ran. Every figure below covers that subset; \
             this is never a gate verdict or a baseline.",
            list.join(", ")
        ));
    } else if partial {
        out.push(String::new());
        out.push(
            "**Partial run** — some cases were never judged; this is not a finished measurement."
                .into(),
        );
    }
    for t in r["targets"].as_array().into_iter().flatten() {
        if let Some(k) = t["not_run"].as_u64().filter(|k| *k > 0) {
            out.push(String::new());
            out.push(format!(
                "**Seat spent** — `{}` did not run {k} case(s). They are not failures: no score \
                 was written for them and they are in no paired test.",
                t["target"].as_str().unwrap_or("?"),
            ));
        }
    }
    out.push(String::new());
    out.push("| target | n | mean [95% CI] | Δ vs baseline (paired p) | pass rate | $ |".into());
    out.push("|---|---:|---|---|---:|---:|".into());
    for t in r["targets"].as_array().into_iter().flatten() {
        out.push(format!(
            "| {} | {} | {} | {} | {} | {} |",
            t["target"].as_str().unwrap_or("?"),
            t["n"].as_u64().map_or("–".into(), |n| n.to_string()),
            mean_ci(t),
            delta(&t["baseline"]),
            t["pass_rate"]
                .as_f64()
                .map_or("–".into(), |p| format!("{:.0}%", p * 100.0)),
            match (t["cost_usd"].as_f64(), t["n"].as_u64()) {
                (Some(c), _) => format!("${c:.4}"),
                (None, Some(0)) => "–".into(),
                (None, _) => "unpriced".into(),
            },
        ));
    }
    if let Some(s) = power_sentence(r) {
        out.push(String::new());
        out.push(s);
    }
    let dims = r["dimensions"].as_array().cloned().unwrap_or_default();
    if dims.len() > 1 {
        out.push(String::new());
        out.push("| dimension | mean | baseline mean |".into());
        out.push("|---|---:|---:|".into());
        for dm in &dims {
            out.push(format!(
                "| {} | {} | {} |",
                dm["key"].as_str().unwrap_or("?"),
                num(&dm["mean"]),
                num(&dm["baseline_mean"]),
            ));
        }
    }
    out.extend(super::mcp::md_lines(r));
    let caveats: Vec<&str> = r["caveats"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    if !caveats.is_empty() {
        out.push(String::new());
        out.push("**Caveats**".into());
        out.extend(caveats.iter().map(|c| format!("- {c}")));
    }
    out.push(String::new());
    out.push(judge_line(&r["judge"]));
    out.push(String::new());
    let digest = r["spec_digest"].as_str().map(|d| &d[..d.len().min(12)]);
    out.push(format!(
        "<sub>LightTrack {}{}</sub>",
        r["lighttrack_version"].as_str().unwrap_or("?"),
        digest.map(|d| format!(" · spec {d}")).unwrap_or_default()
    ));
    out.join("\n") + "\n"
}

/// The smallest drop this run could have seen, in one sentence under the table. Read off the
/// least sensitive target's `power` block, since the gate is only as sharp as its bluntest
/// comparison. No block (no paired test ran, so `no_baseline` among others) means no sentence.
fn power_sentence(r: &Value) -> Option<String> {
    let targets = r["targets"].as_array()?;
    let with_power: Vec<&Value> = targets
        .iter()
        .filter(|t| t["power"]["detectable_drop"].is_number())
        .collect();
    let worst = with_power.iter().copied().max_by(|a, b| {
        let d = |t: &Value| t["power"]["detectable_drop"].as_f64().unwrap_or(0.0);
        d(a).total_cmp(&d(b))
    })?;
    let p = &worst["power"];
    let drop = p["detectable_drop"].as_f64()?;
    let pts = |x: f64| format!("{:.1} pts", x * 100.0);
    let mut s = if r["decision"]["verdict"] == "passed" {
        format!(
            "Passed. This run could detect a drop of {} or more; a smaller one would pass unnoticed.",
            pts(drop)
        )
    } else {
        format!("This run could detect a drop of {} or more.", pts(drop))
    };
    if with_power.len() > 1 {
        let name = worst["target"].as_str().unwrap_or("?");
        s.push_str(&format!(" That is its least sensitive target, `{name}`."));
    }
    // Name the next planning drop the run cannot already see.
    for (key, label) in [("0.05", "5 pts"), ("0.03", "3 pts")] {
        let needed = p["cases_for"][key].as_u64();
        let target_drop: f64 = key.parse().unwrap_or(0.0);
        if let (Some(n), true) = (needed, drop > target_drop) {
            s.push_str(&format!(" {n} cases would detect {label}."));
            break;
        }
    }
    Some(s)
}

fn mean_ci(t: &Value) -> String {
    match (
        t["mean"].as_f64(),
        t["ci_low"].as_f64(),
        t["ci_high"].as_f64(),
    ) {
        (Some(m), Some(lo), Some(hi)) => format!("{m:.3} [{lo:.3}, {hi:.3}]"),
        (Some(m), _, _) => format!("{m:.3}"),
        _ => "–".into(),
    }
}

/// The baseline column says which comparison it was: a paired test with its p, a compare against a
/// fixed score (labelled as such — it is not a test against a previous run), or none.
fn delta(b: &Value) -> String {
    match b["kind"].as_str() {
        Some("paired") => match (b["mean_delta"].as_f64(), b["p"].as_f64()) {
            (Some(d), Some(p)) => format!("{d:+.3} (paired, p={p:.3}, n={})", num(&b["n"])),
            _ => "paired".into(),
        },
        Some("scalar") => format!("vs fixed score {} (not paired)", num(&b["score"])),
        _ => "no baseline".into(),
    }
}

fn judge_line(j: &Value) -> String {
    let trust = j["trust"].as_str().unwrap_or("unknown");
    if trust == "not_applicable" {
        return "**Judge:** none — every dimension is a deterministic check.".into();
    }
    let reasons: Vec<&str> = j["reasons"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    // Track residue (M32): `trusted (outcome)` when the trust rests on outcome-derived labels.
    let trust = crate::gate_outcome::shown(trust, j["label_source"].as_str());
    let mut s = format!(
        "**Judge:** `{}` — trust: {trust}",
        j["model"].as_str().unwrap_or("?")
    );
    if !reasons.is_empty() {
        s.push_str(&format!(" ({})", reasons.join("; ")));
    }
    if let Some(iv) = interval_phrase(&j["interval"]) {
        s.push_str(&format!(" · {iv}"));
    }
    s
}

/// `κ 95% interval [0.36, 0.79], undecided: about 4700 more labels would decide`.
fn interval_phrase(iv: &Value) -> Option<String> {
    let (lo, hi) = (iv["lo"].as_f64()?, iv["hi"].as_f64()?);
    let mut s = format!("κ 95% interval [{lo:.2}, {hi:.2}]");
    match iv["decided"].as_str() {
        Some("undecided") => {
            s.push_str(", undecided");
            if let Some(n) = iv["labels_to_decide"].as_u64() {
                s.push_str(&format!(": about {n} more labels would decide"));
            }
        }
        Some(side) => s.push_str(&format!(", decided ({side})")),
        None => {}
    }
    Some(s)
}

fn num(v: &Value) -> String {
    match v {
        Value::Number(n) => n.to_string(),
        _ => "–".into(),
    }
}
