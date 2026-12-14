//! The MCP builder's report blocks: `mutation` (this spec's `spec check`, recomputed for free beside
//! the gate) and its pull-request comment rows. One top-level block per feature, per the report's
//! ownership rule, so nothing here touches another block.

use serde_json::Value;

use crate::{mutate, spec::ResolvedSpec};

/// Add the blocks a spec earns to a built gate report. A spec with no tool-call or JSON case gets
/// none, so an existing gate's report is byte-identical.
pub(crate) fn attach(r: &mut Value, spec: &ResolvedSpec) {
    match mutate::check(spec) {
        Ok(o) if o.mutants() > 0 || !o.unsynthesizable.is_empty() => {
            r["mutation"] = mutate::block(&o);
        }
        Ok(_) => {}
        Err(e) => eprintln!("report: mutation check skipped ({e:#})"),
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
