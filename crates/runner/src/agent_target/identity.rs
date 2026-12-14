//! Settling, before the first cell, what each agent target of a run **is** (track residue, M32).
//!
//! [`super::digest`] is the function; this is where it is asked. The answer has to exist before
//! anything runs because it is the key every later reader uses — the run report's `target`, the
//! score's rubric label, the previous run a paired test looks up, the matrix row. Computed once,
//! here, from the same source the workspace overlay will read, so the key and the files the
//! harness saw cannot disagree.

use std::path::Path;

use anyhow::{anyhow, Result};
use serde_json::{json, Value};

use lighttrack_core::{BenchTarget, TargetKind};

use super::digest;
use super::workspace::{self, ConfigSource};
use crate::targets::ResolvedTarget;

/// One agent target's identity for this run.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct AgentIdentity {
    /// `agent:<harness>@<digest>` — the harness and what it was told.
    pub(crate) identity: String,
    pub(crate) digest: String,
    /// What this target's run is keyed by: the identity and the model the harness ran. The model
    /// is in the key because the same instructions on two models are two targets, and a key
    /// without it would pair one model's run against the other's history.
    pub(crate) key: String,
    /// The commit `config_ref` named, when the config was read from one.
    pub(crate) config_commit: Option<String>,
    /// Set on the second (third, …) target of a run that is the same target as an earlier one:
    /// that earlier target's key. The pair is an A/A, and this target's key carries `#2`.
    pub(crate) twin_of: Option<String>,
}

impl AgentIdentity {
    /// The `agent` block of the target's run report.
    pub(crate) fn report(&self, t: &BenchTarget) -> Value {
        let TargetKind::Agent {
            harness,
            config,
            config_ref,
        } = &t.kind
        else {
            return Value::Null;
        };
        let mut block = json!({
            "identity": self.identity,
            "config_digest": self.digest,
            "harness": harness,
            "config": config,
            // `null` is the working tree: the config as it was on disk when the run started.
            "config_ref": config_ref,
            "config_commit": self.config_commit,
            "label": t.label,
        });
        if let Some(first) = &self.twin_of {
            block["twin_of"] = json!(first);
        }
        block
    }
}

/// The identity of every target, in the caller's order; `None` for a target that is not an agent.
///
/// Refuses a config file that is not where the target says to read it, before a harness has run.
/// Two targets that turn out to be one — same harness, same model, byte-identical config — are an
/// A/A and are kept: the later one's key takes `#2` so the two runs, their scores and their
/// histories stay apart, and it records whose twin it is.
pub(super) fn resolve(
    repo: &Path,
    targets: &[ResolvedTarget],
) -> Result<Vec<Option<AgentIdentity>>> {
    let mut out: Vec<Option<AgentIdentity>> = Vec::with_capacity(targets.len());
    for rt in targets {
        let t = &rt.target;
        let mut id = one(repo, t).map_err(|e| anyhow!("target '{}': {e}", t.display_label()))?;
        if let Some(id) = &mut id {
            let twins = out
                .iter()
                .flatten()
                .filter(|o| o.twin_of.as_ref().unwrap_or(&o.key) == &id.key)
                .count();
            if twins > 0 {
                id.twin_of = Some(id.key.clone());
                id.key = format!("{}#{}", id.key, twins + 1);
            }
        }
        out.push(id);
    }
    Ok(out)
}

fn one(repo: &Path, t: &BenchTarget) -> std::result::Result<Option<AgentIdentity>, String> {
    let TargetKind::Agent {
        harness,
        config,
        config_ref,
    } = &t.kind
    else {
        return Ok(None);
    };
    let config_commit = match config_ref {
        Some(r) => Some(workspace::resolve_commit(repo, "config_ref", r)?),
        None => None,
    };
    let source = match &config_commit {
        Some(sha) => ConfigSource::Commit(sha),
        None => ConfigSource::WorkingTree,
    };
    let digest = digest::of(repo, config, source).map_err(|e| match config_ref {
        // Say the ref as the operator wrote it, not the sha it resolved to.
        Some(r) => e.replace(digest::AT_CONFIG_REF, &format!("at config_ref `{r}`")),
        None => e,
    })?;
    let identity = digest::identity(harness, &digest);
    Ok(Some(AgentIdentity {
        key: format!("{identity}/{}", t.model_spec()),
        identity,
        digest,
        config_commit,
        twin_of: None,
    }))
}

#[cfg(test)]
mod tests {
    use super::super::e2e::agent;
    use super::super::fake::Fixture;
    use super::*;

    #[test]
    fn a_config_edit_is_a_new_target_and_a_label_is_not() {
        let fx = Fixture::new();
        let head = fx.git(&["rev-parse", "HEAD"]).trim().to_string();
        let ids = |targets: &[ResolvedTarget]| resolve(&fx.repo(), targets);
        let key = |targets: &[ResolvedTarget]| {
            ids(targets).expect("identity")[0]
                .clone()
                .expect("an agent")
                .key
        };

        let unedited = key(&[agent("before", None)]);
        assert!(unedited.starts_with("agent:claude-code@"), "{unedited}");
        assert!(unedited.ends_with("/sonnet"), "{unedited}");
        // The label is the operator's word for it; the key does not move with it.
        assert_eq!(unedited, key(&[agent("renamed", None)]));
        // The working tree and the commit it was checked out from are the same config.
        assert_eq!(unedited, key(&[agent("pinned", Some(&head))]));

        fx.write("CLAUDE.md", "GOOD config, edited\n");
        let edited = key(&[agent("before", None)]);
        assert_ne!(edited, unedited, "an edit is a new target");
        // The pinned target did not move, so the two are now A and B.
        let both = ids(&[agent("tree", None), agent("pinned", Some(&head))]).expect("a/b");
        assert_eq!(both[0].as_ref().map(|i| &i.key), Some(&edited));
        assert_eq!(both[1].as_ref().map(|i| &i.key), Some(&unedited));
        assert_eq!(
            both[1].as_ref().and_then(|i| i.config_commit.clone()),
            Some(head)
        );
    }

    #[test]
    fn two_targets_that_are_one_are_an_a_a_with_two_keys() {
        let fx = Fixture::new();
        let same = [agent("a", None), agent("b", Some("HEAD")), agent("c", None)];
        let ids: Vec<AgentIdentity> = resolve(&fx.repo(), &same)
            .expect("an A/A is a run, not a refusal")
            .into_iter()
            .flatten()
            .collect();
        assert_eq!(ids[0].digest, ids[1].digest);
        assert_eq!(ids[0].twin_of, None);
        assert_eq!(ids[1].key, format!("{}#2", ids[0].key));
        assert_eq!(ids[2].key, format!("{}#3", ids[0].key));
        assert_eq!(ids[1].twin_of.as_ref(), Some(&ids[0].key));
        assert_eq!(
            ids[1].report(&same[1].target)["twin_of"],
            ids[0].key.as_str()
        );
        assert!(ids[0].report(&same[0].target).get("twin_of").is_none());
        // The same instructions on another model are another target, not a twin.
        let mut opus = agent("b", None);
        opus.target.model = "opus".into();
        let two = resolve(&fx.repo(), &[agent("a", None), opus]).expect("two models");
        assert!(two.iter().flatten().all(|i| i.twin_of.is_none()));
    }
}
