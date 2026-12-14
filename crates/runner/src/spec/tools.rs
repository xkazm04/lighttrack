//! The tool lane's spec keys: a target's `tools_file`, a case's structured `expected`, and the
//! case keys `id` and `holdout`.

use std::collections::BTreeSet;
use std::path::Path;

use anyhow::{anyhow, bail, Context, Result};
use serde_json::Value;

use lighttrack_core::{ExpectedCalls, ToolCatalog};

use super::digest::canonical;

/// Load a target's `tools_file` (a `lighttrack-tool-catalog/1` file), refusing it where it cannot
/// work: on an `http:` target, whose endpoint owns its own tools, and on a provider that cannot take
/// caller tools — named, before any call, rather than discovered as prose graded as a choice.
pub(super) fn tools_file(
    t: &Value,
    dir: &Path,
    at: &str,
    provider: Option<&str>,
) -> Result<Option<ToolCatalog>> {
    let Some(f) = t.get("tools_file") else {
        return Ok(None);
    };
    if t.get("http").is_some() {
        bail!(
            "{at}: `tools_file` has no meaning on an `http` target, whose endpoint owns its own \
             tools (an HTTP harness that runs a model with the server's tools is the place for them)"
        );
    }
    if t.get("schema_file").is_some() {
        bail!("{at}: `tools_file` and `schema_file` are exclusive (a tool-using answer is calls, not a schema)");
    }
    if let Some(p) = provider {
        lighttrack_engine::refuse_tools_on(p).map_err(|e| anyhow!("{at}: {e}"))?;
    }
    let path = super::parse::rel(dir, f, &format!("{at}.tools_file"))?;
    let doc = super::parse::read_doc(&path)?;
    let cat = ToolCatalog::parse(&doc).map_err(|e| anyhow!("{}: {e}", path.display()))?;
    if cat.tools.is_empty() {
        bail!("{}: the catalog lists no tools", path.display());
    }
    Ok(Some(cat))
}

/// A case's `expected`: text as before, or — new — a JSON object or array, stored as compact JSON
/// with sorted keys (so two spellings of one expectation are one digest). An object that looks like
/// a tool-call expectation (`calls:`) is validated here, so a malformed constraint is a spec error
/// rather than a 0 on every run.
pub(super) fn expected(c: &Value, at: &str) -> Result<Option<String>> {
    Ok(match c.get("expected") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => Some(s.clone()),
        // YAML reads `expected: 4` as a number; the case means the text "4".
        Some(v @ (Value::Number(_) | Value::Bool(_))) => Some(v.to_string()),
        Some(v @ (Value::Object(_) | Value::Array(_))) => {
            let text = canonical(v);
            if v.get("calls").is_some() {
                ExpectedCalls::parse(&text).map_err(|e| anyhow!("{at}: {e}"))?;
            }
            Some(text)
        }
    })
}

/// A case's `id`: a non-empty string, unique within the spec (`seen` collects them).
pub(super) fn case_id(c: &Value, at: &str, seen: &mut BTreeSet<String>) -> Result<Option<String>> {
    match c.get("id") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) if !s.trim().is_empty() => {
            let id = s.trim().to_string();
            if !seen.insert(id.clone()) {
                bail!("{at}: case id `{id}` is used twice; ids are unique within a spec");
            }
            Ok(Some(id))
        }
        Some(_) => bail!("{at}: `id` must be a non-empty string"),
    }
}

/// A case's `holdout`: `true` marks a case `lt-runner try` never runs; absent (or `false`) is dev.
pub(super) fn holdout(c: &Value, at: &str) -> Result<bool> {
    match c.get("holdout") {
        None | Some(Value::Null) => Ok(false),
        Some(Value::Bool(b)) => Ok(*b),
        Some(_) => Err(anyhow!("{at}: `holdout` must be true or false")),
    }
}

/// The agent loop's budget (`attempts:`) and the mutation check's settings (`mutants:`).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct LoopSettings {
    #[allow(dead_code)] // read by `lt-runner try` (M4)
    pub(crate) attempts: u32,
    pub(crate) mutants: MutantSettings,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct MutantSettings {
    /// Operators to run; empty = every operator.
    pub(crate) operators: Vec<String>,
    /// Mutants per case per operator, at most.
    pub(crate) per_case: usize,
    /// The kill rate each operator must reach, 0–1.
    pub(crate) must_kill: f64,
}

pub(crate) const DEFAULT_ATTEMPTS: u32 = 20;

impl Default for MutantSettings {
    fn default() -> Self {
        MutantSettings {
            operators: Vec::new(),
            per_case: 4,
            must_kill: 1.0,
        }
    }
}

pub(super) fn loop_settings(doc: &Value) -> Result<LoopSettings> {
    let attempts = match doc.get("attempts") {
        None | Some(Value::Null) => DEFAULT_ATTEMPTS,
        Some(v) => v
            .as_u64()
            .filter(|n| (1..=10_000).contains(n))
            .ok_or_else(|| anyhow!("`attempts` must be an integer from 1 to 10000"))?
            as u32,
    };
    let mut mutants = MutantSettings::default();
    if let Some(m) = doc.get("mutants").filter(|m| !m.is_null()) {
        super::keys::check(m, super::keys::MUTANTS, "mutants")?;
        if let Some(ops) = m.get("operators") {
            mutants.operators = serde_json::from_value(ops.clone())
                .context("`mutants.operators` must be a list of operator names")?;
            if let Some(bad) = mutants
                .operators
                .iter()
                .find(|o| !crate::mutate::all_operators().any(|k| k == o.as_str()))
            {
                bail!(
                    "`mutants.operators`: unknown operator '{bad}' (known: {})",
                    crate::mutate::all_operators()
                        .collect::<Vec<_>>()
                        .join(", ")
                );
            }
        }
        if let Some(n) = m.get("per_case") {
            mutants.per_case = n
                .as_u64()
                .filter(|n| *n >= 1)
                .ok_or_else(|| anyhow!("`mutants.per_case` must be a positive integer"))?
                as usize;
        }
        if let Some(k) = m.get("must_kill") {
            mutants.must_kill = k
                .as_f64()
                .filter(|k| (0.0..=1.0).contains(k))
                .ok_or_else(|| anyhow!("`mutants.must_kill` must be a number from 0 to 1"))?;
        }
    }
    Ok(LoopSettings { attempts, mutants })
}
