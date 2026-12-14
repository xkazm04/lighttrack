//! One case of a spec: `input` and `expected`, plus the keys a mined case carries (track residue)
//! and mcp-forge's `holdout`.
//!
//! A case with only the first two keys builds the same `BenchmarkCase` it always did — every added
//! field is absent from the wire when unset — so an authored spec's digest does not move.
//!
//! `source.event` with no `input` is a case whose text is **not in the file**: the repository
//! holds an id and a hash, and the input is fetched from the server the run talks to
//! ([`super::sources`]). `mined` is provenance for a reader; it is checked and then dropped, so
//! re-mining the same case at a later time does not change what the spec measures.

use std::collections::{BTreeMap, BTreeSet};

use anyhow::{anyhow, bail, Context, Result};
use serde::Serialize;
use serde_json::Value;

use lighttrack_core::{BenchmarkCase, CaseClass};

use super::keys;

/// A case whose input has to be fetched: position in the case list, event, expected hash.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub(crate) struct CaseSource {
    /// 0-based position in the spec's case list.
    pub(crate) case: usize,
    pub(crate) event: String,
    pub(crate) sha256: String,
}

/// Every case of a spec, and the ones still waiting for their input.
pub(super) fn all(raw: &[Value]) -> Result<(Vec<BenchmarkCase>, Vec<CaseSource>)> {
    let mut cases = Vec::with_capacity(raw.len());
    let mut sources = Vec::new();
    let mut ids: BTreeSet<String> = BTreeSet::new();
    for (i, c) in raw.iter().enumerate() {
        let at = format!("cases[{i}]");
        let (case, pending) = one(c, &at)?;
        if let Some(id) = &case.id {
            if !ids.insert(id.clone()) {
                bail!(
                    "{at}: case id `{id}` is used twice: it is already another case's; ids are \
                     unique within a spec"
                );
            }
        }
        if let Some((event, sha256)) = pending {
            sources.push(CaseSource {
                case: i,
                event,
                sha256,
            });
        }
        cases.push(case);
    }
    Ok((cases, sources))
}

/// A scalar read as text. YAML reads `expected: 4` as a number; the case means the text "4".
fn text(c: &Value, k: &str, at: &str) -> Result<Option<String>> {
    Ok(match c.get(k) {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => Some(s.clone()),
        Some(v @ (Value::Number(_) | Value::Bool(_))) => Some(v.to_string()),
        Some(_) => bail!("{at}: `{k}` must be text"),
    })
}

fn non_empty(c: &Value, k: &str, at: &str) -> Result<Option<String>> {
    match text(c, k, at)? {
        Some(s) if s.trim().is_empty() => bail!("{at}: `{k}` must not be empty"),
        other => Ok(other.map(|s| s.trim().to_string())),
    }
}

type Pending = Option<(String, String)>;

fn one(c: &Value, at: &str) -> Result<(BenchmarkCase, Pending)> {
    keys::check(c, keys::CASE, at)?;
    let input = text(c, "input", at)?;
    let source = match c.get("source") {
        None | Some(Value::Null) => None,
        Some(s) => {
            let here = format!("{at}.source");
            keys::check(s, keys::CASE_SOURCE, &here)?;
            let event = non_empty(s, "event", &here)?
                .ok_or_else(|| anyhow!("{here}: `event` is required (a recorded event's id)"))?;
            let sha256 = non_empty(s, "sha256", &here)?;
            if let Some(h) = &sha256 {
                let hex = h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit());
                if !hex {
                    bail!("{here}: `sha256` must be 64 hex characters");
                }
            }
            Some((event, sha256.map(|h| h.to_ascii_lowercase())))
        }
    };
    let tier: Option<CaseClass> = match c.get("tier") {
        None | Some(Value::Null) => None,
        // `holdout` is deliberately not a tier: whether an agent may see a case is another key.
        Some(t) => Some(
            serde_json::from_value(t.clone())
                .with_context(|| format!("{at}: `tier` is one of separating, hard, saturated"))?,
        ),
    };
    if let Some(m) = c.get("mined").filter(|m| !m.is_null()) {
        let here = format!("{at}.mined");
        keys::check(m, keys::CASE_MINED, &here)?;
        non_empty(m, "signal", &here)?
            .ok_or_else(|| anyhow!("{here}: `signal` is required (what mined the case)"))?;
        text(m, "at", &here)?;
    }
    let pending = match (&input, &source) {
        (Some(_), _) => None,
        (None, Some((event, Some(sha)))) => Some((event.clone(), sha.clone())),
        (None, Some((_, None))) => bail!(
            "{at}: a case with `source.event` and no `input` needs `source.sha256`, the hash the \
             fetched input is checked against"
        ),
        (None, None) => bail!("{at}: `input` is required (or `source.event` for a recorded one)"),
    };
    Ok((
        BenchmarkCase {
            input: input.unwrap_or_default(),
            // Text as before, or an object or array stored as compact JSON (mcp-forge, §1.2).
            expected: super::tools::expected(c, at)?,
            id: non_empty(c, "id", at)?,
            holdout: super::tools::holdout(c, at)?,
            source_event_id: source.map(|(event, _)| event),
            tier,
            git_ref: git_ref(c, at)?,
            env: env(c, at)?,
            ..Default::default()
        },
        pending,
    ))
}

/// `ref`: where a task's workspace starts. A name or a sha — never an option or a range.
fn git_ref(c: &Value, at: &str) -> Result<Option<String>> {
    let Some(r) = non_empty(c, "ref", at)? else {
        return Ok(None);
    };
    lighttrack_core::agent_target::validate_git_ref("ref", &r).map_err(|e| anyhow!("{at}: {e}"))?;
    Ok(Some(r))
}

/// `env`: literal `NAME: value` pairs for the case's `exec` check. A name must be a variable name
/// and must not look like a credential — the rule a rubric's `check.env` answers to, applied here
/// too because a case's values end up in the same sandbox.
fn env(c: &Value, at: &str) -> Result<Option<BTreeMap<String, String>>> {
    let Some(v) = c.get("env").filter(|v| !v.is_null()) else {
        return Ok(None);
    };
    let here = format!("{at}.env");
    let obj = v
        .as_object()
        .ok_or_else(|| anyhow!("{here} must be a mapping of NAME: value"))?;
    let mut out = BTreeMap::new();
    for name in obj.keys() {
        let ok = name
            .bytes()
            .enumerate()
            .all(|(i, b)| b == b'_' || b.is_ascii_alphabetic() || (i > 0 && b.is_ascii_digit()));
        if name.is_empty() || !ok {
            bail!("{here}: `{name}` is not an environment variable name");
        }
        let value =
            text(v, name, &here)?.ok_or_else(|| anyhow!("{here}: `{name}` has no value"))?;
        out.insert(name.clone(), value);
    }
    lighttrack_core::case_env::validate_case_env(&out).map_err(|e| anyhow!("{here}: {e}"))?;
    Ok((!out.is_empty()).then_some(out))
}
