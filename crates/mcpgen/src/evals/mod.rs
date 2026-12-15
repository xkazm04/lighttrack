//! Tool-use eval suites built from a tool catalog: the skeleton `lt mcp evals init` writes, and the
//! checks `lt mcp evals check` runs before a suite is trusted to gate anything.
//!
//! A suite is an ordinary `bench --spec` file: `lighttrack.yml` (deterministic `tool_call` rubric,
//! a target whose `tools_file` is the catalog) and `cases.jsonl` (one expected-calls case per
//! line). The skill writes each case's user request; the code decides which slots exist, how many
//! are held out, and whether what was written can be trusted.

pub mod check;
mod schema_subset;
pub mod skeleton;
#[cfg(test)]
mod tests;

use std::path::{Path, PathBuf};

use serde_json::Value;

use lighttrack_core::ToolCatalog;

pub use check::check;
pub use skeleton::{init, Skeleton, SkeletonOptions};

/// A suite as `evals check` reads it: the spec, its catalog, its cases.
#[derive(Debug, Clone)]
pub struct Suite {
    pub spec: Value,
    pub catalog: ToolCatalog,
    pub cases: Vec<Value>,
}

fn read_doc(p: &Path) -> Result<Value, String> {
    let text = std::fs::read_to_string(p).map_err(|e| format!("reading {}: {e}", p.display()))?;
    let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("");
    if ext == "json" || text.trim_start().starts_with('{') {
        serde_json::from_str(&text).map_err(|e| format!("{}: {e}", p.display()))
    } else {
        serde_norway::from_str(&text).map_err(|e| format!("{}: {e}", p.display()))
    }
}

/// Cases from a `.jsonl` file (one per line), or a JSON / YAML list.
fn read_cases(p: &Path) -> Result<Vec<Value>, String> {
    let text = std::fs::read_to_string(p).map_err(|e| format!("reading {}: {e}", p.display()))?;
    let t = text.trim_start();
    if t.starts_with('[') {
        return serde_json::from_str(t).map_err(|e| format!("{}: {e}", p.display()));
    }
    if p.extension().and_then(|e| e.to_str()) == Some("jsonl") || t.starts_with('{') {
        return text
            .lines()
            .enumerate()
            .filter(|(_, l)| !l.trim().is_empty())
            .map(|(i, l)| {
                serde_json::from_str(l).map_err(|e| format!("{} line {}: {e}", p.display(), i + 1))
            })
            .collect();
    }
    let v: Value = serde_norway::from_str(&text).map_err(|e| format!("{}: {e}", p.display()))?;
    v.as_array()
        .cloned()
        .ok_or_else(|| format!("{}: expected a list of cases", p.display()))
}

fn rel(dir: &Path, v: &Value, key: &str) -> Result<PathBuf, String> {
    let s = v
        .as_str()
        .ok_or_else(|| format!("`{key}` must be a path string"))?;
    Ok(dir.join(s))
}

/// Load a suite from its spec file: the first target's `tools_file`, and `cases` or `cases_file`,
/// both relative to the spec's directory.
pub fn load_suite(spec_path: &Path) -> Result<Suite, String> {
    let spec = read_doc(spec_path)?;
    let dir = spec_path.parent().unwrap_or(Path::new("."));
    let tools_file = spec["targets"]
        .as_array()
        .into_iter()
        .flatten()
        .find_map(|t| t.get("tools_file"))
        .ok_or(
            "no target carries `tools_file`; a tool-use suite needs the catalog the model is \
             offered (a lane-2 spec's `http` harness carries none: check the lane-1 spec over the \
             same cases, e.g. `lt mcp evals check lighttrack.yml`)",
        )?;
    let cat_path = rel(dir, tools_file, "tools_file")?;
    let catalog = ToolCatalog::parse(&read_doc(&cat_path)?)
        .map_err(|e| format!("{}: {e}", cat_path.display()))?;
    let cases = match (spec.get("cases"), spec.get("cases_file")) {
        (Some(c), None) => c.as_array().cloned().ok_or("`cases` must be a list")?,
        (None, Some(f)) => read_cases(&rel(dir, f, "cases_file")?)?,
        _ => return Err("give exactly one of `cases` and `cases_file`".into()),
    };
    Ok(Suite {
        spec,
        catalog,
        cases,
    })
}
