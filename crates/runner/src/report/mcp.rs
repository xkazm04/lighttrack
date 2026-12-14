//! The MCP builder's report blocks: `mutation` (this spec's `spec check`, recomputed for free beside
//! the gate) and `tools` (per-tool pass, confusions, argument misses, the holdout gap), with their
//! pull-request comment rows. One top-level block per feature, per the report's ownership rule, so
//! nothing here touches another block.

use serde_json::{json, Value};

use lighttrack_core::BenchmarkRun;

use super::tools::{self, Row};
use crate::{mutate, spec::ResolvedSpec};

/// Add the blocks a spec earns to a built gate report. A spec with no tool-call or JSON case gets
/// none, so an existing gate's report is byte-identical.
pub(crate) fn attach(r: &mut Value, spec: &ResolvedSpec, runs: &[BenchmarkRun]) {
    match mutate::check(spec) {
        Ok(o) if o.mutants() > 0 || !o.unsynthesizable.is_empty() => {
            r["mutation"] = mutate::block(&o);
        }
        Ok(_) => {}
        Err(e) => eprintln!("report: mutation check skipped ({e:#})"),
    }
    let mut rows = Vec::new();
    let mut truncated = false;
    for run in runs {
        let label = run.report["target"].as_str().unwrap_or("?");
        truncated |= run.report["cases_truncated"] == json!(true);
        for c in run.report["cases"].as_array().into_iter().flatten() {
            let Some(facts) = c.get("tool") else { continue };
            // Case ids in a run report are 1-based positions in the spec's case list.
            let idx = c["case"].as_u64().unwrap_or(0) as usize;
            rows.push(Row {
                target: label,
                facts,
                pass: c["pass"].as_bool().unwrap_or(false),
                holdout: idx >= 1 && spec.cases.get(idx - 1).is_some_and(|k| k.holdout),
            });
        }
    }
    if !rows.is_empty() {
        let mut b = tools::block(&rows);
        if truncated {
            // The run report logs a bounded prefix of its cases; say so rather than imply all.
            b["cases_truncated"] = json!(true);
        }
        r["tools"] = b;
    }
}

/// Comment rows for the blocks present in `r`.
pub(crate) fn md_lines(r: &Value) -> Vec<String> {
    let mut out = Vec::new();
    let m = &r["mutation"];
    if let Some(by) = m["by_operator"].as_object() {
        let total: u64 = by.values().filter_map(|t| t["n"].as_u64()).sum();
        let killed: u64 = by.values().filter_map(|t| t["killed"].as_u64()).sum();
        let blind: Vec<&str> = m["blind"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        let unsat = m["unsynthesizable"].as_array().map_or(0, Vec::len);
        let verdict = if unsat > 0 {
            format!("{unsat} case(s) cannot be satisfied as written")
        } else if blind.is_empty() {
            "every operator at must_kill".to_string()
        } else {
            format!("**blind** on {}", blind.join(", "))
        };
        out.push(String::new());
        out.push(format!(
            "**Mutation check:** {killed}/{total} mutants killed — {verdict} (`lt-runner spec check`)"
        ));
    }
    let t = &r["tools"];
    if t.is_object() {
        let mut parts = Vec::new();
        for g in t["holdout_gap"].as_array().into_iter().flatten() {
            parts.push(format!(
                "holdout gap {:+.2} on {} (dev {} vs held out {})",
                g["gap"].as_f64().unwrap_or(0.0),
                g["target"].as_str().unwrap_or("?"),
                g["dev"],
                g["holdout"]
            ));
        }
        if let Some(c) = t["confusions"].as_array().and_then(|c| c.first()) {
            parts.push(format!(
                "most confused: `{}` → `{}` ({})",
                c["expected"].as_str().unwrap_or("?"),
                c["chose"].as_str().unwrap_or("?"),
                c["n"]
            ));
        }
        if let Some(m) = t["arg_misses"].as_array().and_then(|m| m.first()) {
            parts.push(format!(
                "most missed argument: `{}.{}` ({})",
                m["tool"].as_str().unwrap_or("?"),
                m["arg"].as_str().unwrap_or("?"),
                m["n"]
            ));
        }
        if !parts.is_empty() {
            out.push(String::new());
            out.push(format!("**Tools:** {}", parts.join(" · ")));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_comment_names_a_blind_operator_and_stays_silent_without_the_block() {
        let r = json!({ "mutation": {
            "by_operator": { "tool_swap": { "n": 3, "killed": 3 }, "arg_perturb": { "n": 3, "killed": 2 } },
            "blind": ["arg_perturb"], "unsynthesizable": [],
        }});
        let lines = md_lines(&r).join("\n");
        assert!(lines.contains("5/6 mutants killed"), "{lines}");
        assert!(lines.contains("**blind** on arg_perturb"), "{lines}");
        assert!(md_lines(&json!({})).is_empty());
    }
}
