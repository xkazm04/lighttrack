//! Refusing unknown keys in a spec, by name and by where they sit.
//!
//! A spec is operator-typed YAML, and serde's default is to ignore a key it does not know. Here
//! that default is the failure mode: `targts:` would leave a benchmark with no targets, and
//! `wieght: 3` would quietly run at weight 1. Every map in the spec is checked against the keys its
//! position allows before anything is deserialized.
//!
//! The spec's own vocabulary (top level, a target, a case) is the contract and is written here. The
//! rubric's is not: it is core's `RubricDimension` / `DimensionCheck`, read from their JSON schema,
//! so a field added to the rubric in core is accepted here without a second edit.

use anyhow::{bail, Result};
use serde_json::Value;

pub(crate) const TOP: &[&str] = &[
    "name",
    "project",
    "judge",
    "rubric",
    "rubric_file",
    "targets",
    "cases",
    "cases_file",
    "baseline_score",
    // mcp-forge: the agent loop's attempt budget and the mutation check's settings.
    "attempts",
    "mutants",
];
pub(crate) const TARGET: &[&str] = &[
    "label",
    "provider",
    "model",
    "effort",
    "system_prompt",
    "system_prompt_file",
    "schema_file",
    "http",
    // Track residue (M32) appended `agent`; other tracks append after it.
    "agent",
    // mcp-forge: the tools the target's model may call (a `lighttrack-tool-catalog/1` file).
    "tools_file",
];
/// A target's `agent`: the harness, the config files under test, and the ref they are read from.
pub(crate) const TARGET_AGENT: &[&str] = &["harness", "config", "config_ref"];
// Track residue (M32) appended `id` … `env`, in this order; other tracks append after them.
// mcp-forge appended `holdout`: a case `lt-runner try` never runs and the gate always does; and
// `fixes`: the production failure a regression case reproduces, which `spec admit` must prove.
pub(crate) const CASE: &[&str] = &[
    "input", "expected", "id", "source", "tier", "mined", "ref", "env", "holdout", "fixes",
];
/// A case's `source`: the recorded event its input is, and the sha256 that input must hash to.
pub(crate) const CASE_SOURCE: &[&str] = &["event", "sha256"];
/// A case's `mined`: provenance a proposal wrote. Read and checked, never run on.
pub(crate) const CASE_MINED: &[&str] = &["signal", "at"];
/// The `mutants:` block (`lt-runner spec check`).
pub(crate) const MUTANTS: &[&str] = &["operators", "per_case", "must_kill"];
const RUBRIC: &[&str] = &["name", "threshold", "dimensions", "hide_expected"];

/// Refuse any key of `map` (at `at`, e.g. `targets[1]`) that is not in `allowed`.
pub(crate) fn check(map: &Value, allowed: &[&str], at: &str) -> Result<()> {
    let Some(obj) = map.as_object() else {
        bail!("{at} must be a mapping, got {}", kind(map));
    };
    for k in obj.keys() {
        if !allowed.contains(&k.as_str()) {
            bail!(
                "unknown key `{k}` in {at} (expected one of: {})",
                allowed.join(", ")
            );
        }
    }
    Ok(())
}

/// Check a rubric object: its own keys, each dimension's, and each dimension's `check` block.
pub(crate) fn check_rubric(rubric: &Value, at: &str) -> Result<()> {
    check(rubric, RUBRIC, at)?;
    let dims = schema_properties::<lighttrack_core::rubric::RubricDimension>();
    let checks = schema_properties::<lighttrack_core::rubric::DimensionCheck>();
    let dim_keys: Vec<&str> = dims.iter().map(String::as_str).collect();
    let check_keys: Vec<&str> = checks.iter().map(String::as_str).collect();
    for (i, d) in rubric
        .get("dimensions")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .enumerate()
    {
        let here = format!("{at}.dimensions[{i}]");
        check(d, &dim_keys, &here)?;
        if let Some(c) = d.get("check") {
            check(c, &check_keys, &format!("{here}.check"))?;
        }
    }
    Ok(())
}

/// The property names a type's JSON schema declares.
fn schema_properties<T: schemars::JsonSchema>() -> Vec<String> {
    let schema = serde_json::to_value(schemars::schema_for!(T)).unwrap_or(Value::Null);
    schema
        .get("properties")
        .and_then(Value::as_object)
        .map(|p| p.keys().cloned().collect())
        .unwrap_or_default()
}

fn kind(v: &Value) -> &'static str {
    match v {
        Value::Null => "nothing",
        Value::Bool(_) => "a boolean",
        Value::Number(_) => "a number",
        Value::String(_) => "a string",
        Value::Array(_) => "a list",
        Value::Object(_) => "a mapping",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn an_unknown_key_is_named_with_where_it_sits() {
        let e = check(&json!({ "name": "x", "targts": [] }), TOP, "the spec")
            .unwrap_err()
            .to_string();
        assert!(e.contains("`targts`") && e.contains("the spec"), "{e}");
    }

    #[test]
    fn rubric_keys_come_from_core_not_a_copy() {
        let ok = json!({ "threshold": 0.8, "dimensions": [
            { "key": "ok", "kind": "exact", "weight": 1, "check": { "path": "/answer" } }
        ]});
        check_rubric(&ok, "rubric").expect("every key here is core's");
        let typo = json!({ "dimensions": [{ "key": "ok", "wieght": 2 }] });
        let e = check_rubric(&typo, "rubric").unwrap_err().to_string();
        assert!(
            e.contains("`wieght`") && e.contains("rubric.dimensions[0]"),
            "{e}"
        );
        let bad_check = json!({ "dimensions": [{ "key": "ok", "check": { "pth": "/a" } }] });
        let e = check_rubric(&bad_check, "rubric").unwrap_err().to_string();
        assert!(e.contains("rubric.dimensions[0].check"), "{e}");
    }
}
