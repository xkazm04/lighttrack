//! What `lt judges forge` prints. Plain lines, so the output reads the same in a terminal, a log
//! and a pipe.

use std::io::Write;

use anyhow::Result;
use serde_json::Value;

fn kappa(v: &Value) -> String {
    let Some(k) = v["kappa"].as_f64() else {
        return "kappa undefined (one class on a side)".to_string();
    };
    match (v["kappa_lo"].as_f64(), v["kappa_hi"].as_f64()) {
        (Some(lo), Some(hi)) => format!("kappa {k:.3} (95% {lo:.2} to {hi:.2})"),
        _ => format!("kappa {k:.3}"),
    }
}

fn line_of(v: &Value) -> String {
    v.as_f64().map_or_else(|| "?".into(), |t| format!("{t:.2}"))
}

pub(super) fn split(out: &mut dyn Write, s: &Value, excluded: Option<&Value>) -> Result<()> {
    writeln!(
        out,
        "split {}\n  rubric {}   judge {}",
        s["id"].as_str().unwrap_or("?"),
        s["rubric_id"].as_str().unwrap_or("?"),
        s["judge"].as_str().unwrap_or("?"),
    )?;
    let state = match (s.get("unsealed_at"), s.get("accepted_rubric_id")) {
        (Some(_), Some(r)) => format!("read; accepted as rubric {}", r.as_str().unwrap_or("?")),
        (Some(_), None) => "read".to_string(),
        _ => "closed".to_string(),
    };
    writeln!(
        out,
        "  train  {} pairs on {} cases\n  sealed {} pairs on {} cases ({state})",
        s["train_n"], s["train_cases"], s["sealed_n"], s["sealed_cases"],
    )?;
    let left_out = |k: &str| excluded.and_then(|e| e[k].as_u64()).unwrap_or(0);
    if left_out("no_case") + left_out("other_benchmark") > 0 {
        writeln!(
            out,
            "  left out: {} labelled verdicts on no benchmark case, {} on another benchmark",
            left_out("no_case"),
            left_out("other_benchmark"),
        )?;
    }
    Ok(())
}

/// The train-half table of a `POST /v1/judge-trials` answer, best first, stock marked.
pub(super) fn trials(out: &mut dyn Write, v: &Value) -> Result<()> {
    let stock = &v["stock"];
    writeln!(
        out,
        "\ntrain half, the judge as it is (pass line {}): {}",
        line_of(&stock["threshold"]),
        kappa(stock),
    )?;
    writeln!(out, "\n  pass line  kappa   95% interval   vs stock  trial")?;
    for t in v["trials"].as_array().into_iter().flatten() {
        let k = t["kappa"].as_f64().unwrap_or(f64::NAN);
        let interval = match (t["kappa_lo"].as_f64(), t["kappa_hi"].as_f64()) {
            (Some(lo), Some(hi)) => format!("{lo:.2} to {hi:.2}"),
            _ => "-".to_string(),
        };
        let delta = stock["kappa"]
            .as_f64()
            .map_or_else(|| "-".to_string(), |s| format!("{:+.3}", k - s));
        writeln!(
            out,
            "  {:<9}  {k:.3}   {interval:<13}  {delta:<8}  {}",
            line_of(&t["candidate"]["threshold"]),
            t["id"].as_str().unwrap_or("?"),
        )?;
    }
    for s in v["skipped"].as_array().into_iter().flatten() {
        writeln!(
            out,
            "  {:<9}  not tried: the judge or the labels have one class at this line",
            line_of(&s["threshold"]),
        )?;
    }
    let id = v["split_id"].as_str().unwrap_or("<split>");
    if v["unsealed"].as_bool() == Some(true) {
        writeln!(
            out,
            "\nThis split's sealed half was already read; these rows are train-half only."
        )?;
    } else {
        writeln!(
            out,
            "\nThese numbers are from the half the thresholds were tried on, so the best of them \
             flatters itself.\nnext: lt judges forge --split {id} --unseal --trial <trial>\n      \
             The sealed half is read once. Pick one candidate before you look."
        )?;
    }
    Ok(())
}

/// Stock and the chosen candidate on the sealed half.
pub(super) fn sealed(out: &mut dyn Write, split_id: &str, r: &Value) -> Result<()> {
    let (stock, tuned) = (&r["stock"], &r["tuned"]);
    writeln!(
        out,
        "sealed half ({} pairs), read once:\n  as it is  pass line {}: {}\n  candidate pass line {}: {}",
        stock["n"],
        line_of(&stock["threshold"]),
        kappa(stock),
        line_of(&tuned["threshold"]),
        kappa(tuned),
    )?;
    if let Some(d) = r["difference"].as_f64() {
        writeln!(out, "  difference {d:+.3}")?;
    }
    let prior = r["prior_unseals"].as_u64().unwrap_or(0);
    if prior > 0 {
        writeln!(
            out,
            "  These sealed cases were read {prior} time(s) before by earlier splits of this \
             rubric and judge. Each look after the first is weaker evidence."
        )?;
    }
    match r["verdict"].as_str() {
        Some("better") => writeln!(
            out,
            "verdict: better\nnext: lt judges forge --split {split_id} --accept   (admin key)"
        )?,
        _ => writeln!(
            out,
            "verdict: not_better\nThe pass line did not help on labels it never saw. Keep the \
             rubric as it is; a clearer rubric or another judge model is the next thing to try."
        )?,
    }
    Ok(())
}

pub(super) fn accepted(out: &mut dyn Write, v: &Value, benchmark: Option<&str>) -> Result<()> {
    let r = &v["rubric"];
    let to = line_of(&v["threshold"]["to"]);
    writeln!(
        out,
        "rubric {} (version {}) supersedes {}: pass line {} -> {to}",
        r["id"].as_str().unwrap_or("?"),
        r["version"],
        v["supersedes"].as_str().unwrap_or("?"),
        line_of(&v["threshold"]["from"]),
    )?;
    writeln!(
        out,
        "trust: unknown. Nothing was certified: a new version inherits nothing.\nTo earn it:\n  \
         1. Run the benchmark under the new pass line.\n       spec file: set `threshold: {to}` \
         under `rubric:` and run `lt-runner bench --spec <file>`\n       (a spec defines its own \
         rubric, so that run's rubric is the one to label)\n       API-defined: create the \
         benchmark with `rubric_id: {}`\n  2. lt labels sprint --benchmark {} --labeler <you>",
        r["id"].as_str().unwrap_or("?"),
        benchmark.unwrap_or("<benchmark_id>"),
    )?;
    Ok(())
}

/// Every trial on a split's record, oldest first.
pub(super) fn ledger(out: &mut dyn Write, v: &Value) -> Result<()> {
    let rows = v["trials"].as_array().cloned().unwrap_or_default();
    writeln!(out, "\n{} trial(s) on record:", rows.len())?;
    for t in &rows {
        // A judge model candidate (`lt-runner judge-forge`) has a judge where a threshold
        // candidate has a pass line.
        let candidate = match t["candidate"]["judge"].as_str() {
            Some(j) => format!("judge {j}"),
            None => format!("pass line {}", line_of(&t["candidate"]["threshold"])),
        };
        writeln!(
            out,
            "  {:<6} {candidate}  kappa {:.3}  {}",
            t["half"].as_str().unwrap_or("?"),
            t["kappa"].as_f64().unwrap_or(f64::NAN),
            t["id"].as_str().unwrap_or("?"),
        )?;
    }
    if let Some(r) = v["split"].get("sealed_result") {
        writeln!(out)?;
        sealed(out, v["split"]["id"].as_str().unwrap_or("?"), r)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_ledger_names_a_judge_candidate_by_its_judge() {
        let v = json!({ "split": { "id": "sp1" }, "trials": [
            { "id": "t1", "half": "train", "kappa": 0.4, "candidate": { "threshold": 0.9 } },
            { "id": "t2", "half": "train", "kappa": 0.5,
              "candidate": { "judge": "openai/gpt-x", "spec": "openai/gpt-x@high" } },
        ]});
        let mut out = Vec::new();
        ledger(&mut out, &v).expect("write");
        let text = String::from_utf8(out).expect("utf8");
        assert!(
            text.contains("train  pass line 0.90  kappa 0.400  t1"),
            "{text}"
        );
        assert!(
            text.contains("train  judge openai/gpt-x  kappa 0.500  t2"),
            "{text}"
        );
    }
}
