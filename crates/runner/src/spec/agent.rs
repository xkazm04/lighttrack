//! An `agent` target in a spec (track residue, M32):
//!
//! ```yaml
//! targets:
//!   - label: with-skills            # optional
//!     agent:
//!       harness: claude-code
//!       config: [CLAUDE.md, .claude/skills]
//!       config_ref: main            # optional; absent = the working tree
//!     model: sonnet
//!     effort: high                  # optional
//! ```
//!
//! The harness owns its provider and its instructions, so the keys that state those for a model
//! target are refused here rather than carried and ignored.

use anyhow::{anyhow, bail, Result};
use serde_json::Value;

use lighttrack_core::agent_target::{default_label, harness_provider, AGENT_HARNESSES};
use lighttrack_core::{BenchTarget, TargetKind};

use super::keys;

/// Build the target at `at` from its `agent:` block `a`.
pub(super) fn target(t: &Value, a: &Value, at: &str) -> Result<BenchTarget> {
    let here = format!("{at}.agent");
    keys::check(a, keys::TARGET_AGENT, &here)?;
    for k in [
        "provider",
        "system_prompt",
        "system_prompt_file",
        "schema_file",
        "http",
    ] {
        if t.get(k).is_some() {
            bail!(
                "{at}: `{k}` has no meaning on an `agent` target — the harness owns its provider, \
                 and its instructions are the `config` files"
            );
        }
    }
    let text = |v: &Value, k: &str, at: &str| -> Result<Option<String>> {
        match v.get(k) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(s)) if !s.trim().is_empty() => Ok(Some(s.trim().to_string())),
            Some(_) => bail!("{at}: `{k}` must be non-empty text"),
        }
    };
    let harness = text(a, "harness", &here)?.ok_or_else(|| {
        anyhow!(
            "{here}: `harness` is required (one of: {})",
            AGENT_HARNESSES.join(", ")
        )
    })?;
    let provider = harness_provider(&harness).ok_or_else(|| {
        anyhow!(
            "{here}: harness `{harness}` is not one this build drives (expected one of: {})",
            AGENT_HARNESSES.join(", ")
        )
    })?;
    let config: Vec<String> = match a.get("config") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(items)) => items
            .iter()
            .map(|p| {
                p.as_str()
                    .map(str::to_string)
                    .ok_or_else(|| anyhow!("{here}: `config` is a list of repository paths"))
            })
            .collect::<Result<_>>()?,
        Some(_) => bail!("{here}: `config` is a list of repository paths"),
    };
    let model = text(t, "model", at)?
        .ok_or_else(|| anyhow!("{at}: `model` is required (the model the harness runs)"))?;
    let label = text(t, "label", at)?.unwrap_or_else(|| default_label(&harness, &model));
    let target = BenchTarget {
        provider: provider.to_string(),
        model,
        system_prompt: None,
        label: Some(label),
        prompt_ref: None,
        effort: super::parse::effort(t, at)?,
        kind: TargetKind::Agent {
            harness,
            config,
            config_ref: text(a, "config_ref", &here)?,
        },
        limits: None,
        schema: None,
        // An agent target's tools are the harness's own MCP config (contract §1.8).
        tools: None,
    };
    target.validate_agent().map_err(|e| anyhow!("{at}: {e}"))?;
    Ok(target)
}
