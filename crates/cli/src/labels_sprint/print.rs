//! What the sprint prints: the session header, one item, and the result.

use std::io::Write;

use anyhow::Result;
use serde_json::Value;

fn text(v: &Value) -> &str {
    v.as_str().unwrap_or("")
}

pub(super) fn header(out: &mut dyn Write, s: &Value) -> Result<()> {
    let n = s["queue"].as_array().map_or(0, Vec::len);
    writeln!(
        out,
        "Label sprint {}: {n} items of benchmark {} (judge {}).",
        text(&s["id"]),
        text(&s["benchmark_id"]),
        text(&s["judge"])
    )?;
    let (fail, pass) = (&s["strata"]["judge_fail"], &s["strata"]["judge_pass"]);
    writeln!(
        out,
        "Sampled from {fail} cells the judge failed and {pass} it passed. Left out: {} with no \
         stored answer, {} already labelled.",
        s["excluded"]["no_candidate"], s["excluded"]["already_labelled"]
    )?;
    match s["dimension"].as_str() {
        Some(d) => writeln!(
            out,
            "Measuring dimension `{d}` at {}. Gates read the overall verdict, so this session \
             will not change what a gate reads.",
            s["threshold"]
        )?,
        None => writeln!(
            out,
            "Measuring the overall verdict at the rubric's pass line, {}.",
            s["threshold"]
        )?,
    }
    if s["blind"] == false {
        writeln!(
            out,
            "Not blind: the judge's verdict is shown, and this session will not write a \
             calibration."
        )?;
    } else {
        writeln!(
            out,
            "Blind: the judge's verdict is hidden until you finish."
        )?;
    }
    Ok(())
}

fn block(out: &mut dyn Write, title: &str, body: &str) -> Result<()> {
    writeln!(out, "{title}:")?;
    for line in body.lines() {
        writeln!(out, "  {line}")?;
    }
    Ok(())
}

pub(super) fn item(out: &mut dyn Write, item: &Value) -> Result<()> {
    writeln!(
        out,
        "\n--- {} of {} (case {}) ---",
        item["position"], item["total"], item["case_index"]
    )?;
    match item["input"].as_str() {
        Some(i) => block(out, "Input", i)?,
        None => writeln!(out, "Input: not stored with this benchmark.")?,
    }
    block(out, "Answer", text(&item["candidate"]))?;
    if item["candidate_truncated"] == true {
        writeln!(
            out,
            "  (cut at the stored length; the judge read the same text)"
        )?;
    }
    let rubric = &item["rubric"];
    if let Some(criteria) = rubric["criteria"].as_array() {
        writeln!(out, "Rubric ({}):", text(&rubric["name"]))?;
        for c in criteria {
            writeln!(out, "  {}: {}", text(&c["key"]), text(&c["description"]))?;
        }
    } else {
        block(out, "Rubric", text(&rubric["text"]))?;
    }
    if let Some(j) = item.get("judge") {
        writeln!(
            out,
            "Judge: {} ({}). {}",
            if j["pass"] == true { "pass" } else { "fail" },
            j["value"],
            text(&j["reasoning"])
        )?;
    }
    Ok(())
}

/// The one line that says what to do next.
pub(super) fn next_step(id: &str, r: &Value) -> String {
    match r["next"]["step"].as_str() {
        Some("decided") => "decided: the interval is clear of the bar".to_string(),
        Some("undecided") => match r["next"]["labels_to_decide"].as_u64() {
            Some(n) => format!("undecided: about {n} more labels would decide"),
            None => "undecided: more labels would narrow the interval".to_string(),
        },
        Some("stop") => {
            "stop: this judge will not clear the bar by labelling; run lt judges forge".to_string()
        }
        _ => format!(
            "continue: {} items remain; lt labels sprint --resume {id}",
            r["remaining"]
        ),
    }
}

pub(super) fn result(out: &mut dyn Write, id: &str, r: &Value) -> Result<()> {
    writeln!(
        out,
        "\nResult: {} answered, {} remaining.",
        r["answered"], r["remaining"]
    )?;
    if let Some(t) = r.get("table") {
        let cell = |k: &str| t[k].as_f64().unwrap_or(0.0);
        writeln!(out, "               human pass  human fail")?;
        writeln!(
            out,
            "  judge pass   {:>10.1}  {:>10.1}",
            cell("pass_pass"),
            cell("pass_fail")
        )?;
        writeln!(
            out,
            "  judge fail   {:>10.1}  {:>10.1}",
            cell("fail_pass"),
            cell("fail_fail")
        )?;
        writeln!(out, "  (weighted to the cells the queue was sampled from)")?;
    }
    if let Some(k) = r["kappa"].as_f64() {
        let interval = match (r["interval"]["lo"].as_f64(), r["interval"]["hi"].as_f64()) {
            (Some(lo), Some(hi)) => format!(", 95% interval {lo:.2} to {hi:.2}"),
            _ => String::new(),
        };
        writeln!(
            out,
            "kappa {k:.3}{interval} (bar {:.2})",
            r["kappa_bar"].as_f64().unwrap_or(0.6)
        )?;
    }
    match (r["recorded"] == true, r["not_recorded"].as_str()) {
        (true, _) => writeln!(
            out,
            "Calibration {} recorded.",
            text(&r["calibration"]["id"])
        )?,
        (false, Some("not_blind")) => writeln!(
            out,
            "Nothing recorded: the session was not blind (not_blind)."
        )?,
        (false, Some("unanswered")) => writeln!(
            out,
            "Nothing recorded: a calibration needs the whole queue answered."
        )?,
        (false, _) => writeln!(
            out,
            "Nothing recorded: the answers have one class on a side, so kappa is undefined."
        )?,
    }
    let trust = &r["trust"];
    let why = trust["reasons"]
        .as_array()
        .and_then(|a| a.first())
        .map(|w| format!(" ({})", text(w)))
        .unwrap_or_default();
    writeln!(out, "The gate now reads: {}{why}", text(&trust["trust"]))?;
    writeln!(out, "{}", next_step(id, r))?;
    Ok(())
}
