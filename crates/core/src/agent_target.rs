//! The rules of an `agent` target (track residue, M32): which harnesses exist, what a config path
//! and a git ref may look like, and which of a target's other fields mean nothing on one.
//!
//! They live in `core` because two crates answer to them: the runner, which parses a spec and runs
//! the harness, and the API, which stores the matrix a spec lands as. A path the runner would
//! refuse must be a 400 at write time, not a surprise inside the run.

use crate::bench_target::{BenchTarget, TargetKind};

/// The one harness this build drives: the Claude Code CLI, through the engine's edit-mode seam.
pub const HARNESS_CLAUDE_CODE: &str = "claude-code";

/// Every harness an `agent` target may name.
pub const AGENT_HARNESSES: &[&str] = &[HARNESS_CLAUDE_CODE];

/// The engine provider a harness's run is recorded under — what the price book and the judge's
/// self-preference check read. `None` for a harness this build does not drive.
pub fn harness_provider(harness: &str) -> Option<&'static str> {
    (harness == HARNESS_CLAUDE_CODE).then_some("claude")
}

/// The label an unlabelled agent target is shown under.
pub fn default_label(harness: &str, model: &str) -> String {
    format!("agent:{harness}/{model}")
}

/// A config path is repository-relative, forward-slashed, and stays inside the checkout.
///
/// It is copied into a workspace the harness then reads, so `..`, an absolute path or a drive
/// letter would be a way to plant a file somewhere else on the host; `.git` would be a way to
/// rewrite the workspace's own history. All refused by name.
pub fn validate_config_path(path: &str) -> Result<(), String> {
    let bad = |why: &str| Err(format!("agent config path `{path}` {why}"));
    if path.trim().is_empty() {
        return Err("agent config has an empty path".to_string());
    }
    if path != path.trim() || path.chars().any(char::is_control) {
        return bad("has leading/trailing space or a control character");
    }
    if path.contains('\\') {
        return bad("uses `\\`; write repository paths with `/`");
    }
    if path.starts_with('/') || path.contains(':') {
        return bad("is not relative to the repository root");
    }
    for part in path.split('/') {
        match part {
            "" | "." => return bad("has an empty or `.` segment"),
            ".." => return bad("leaves the repository (`..`)"),
            p if p.eq_ignore_ascii_case(".git") => return bad("reaches into `.git`"),
            _ => {}
        }
    }
    Ok(())
}

/// A git ref as it may be written in a spec (`ref`, `config_ref`): a name, a sha, or a simple
/// revision expression. Never something `git` would read as an option or a range.
pub fn validate_git_ref(what: &str, r: &str) -> Result<(), String> {
    let ok_char = |c: char| c.is_ascii_alphanumeric() || "/._-~^@{}".contains(c);
    if r.is_empty() || r.len() > 200 {
        return Err(format!("`{what}` must be a git ref of 1..=200 characters"));
    }
    if r.starts_with('-') || r.contains("..") || !r.chars().all(ok_char) {
        return Err(format!(
            "`{what}` = `{r}` is not a git ref this accepts (a branch, tag or sha; no leading `-`, \
             no `..`, no spaces)"
        ));
    }
    Ok(())
}

impl BenchTarget {
    /// `Err(reason)` when this is an `agent` target that could not run; `Ok` for every other kind.
    pub fn validate_agent(&self) -> Result<(), String> {
        let TargetKind::Agent {
            harness,
            config,
            config_ref,
        } = &self.kind
        else {
            return Ok(());
        };
        let Some(provider) = harness_provider(harness) else {
            return Err(format!(
                "agent harness `{harness}` is not one this build drives (expected one of: {})",
                AGENT_HARNESSES.join(", ")
            ));
        };
        if self.provider != provider {
            return Err(format!(
                "an agent target on `{harness}` runs under provider `{provider}`, not `{}`",
                self.provider
            ));
        }
        if self.model.trim().is_empty() {
            return Err("an agent target needs a `model`".to_string());
        }
        // The files under test are the harness's instructions. A second, inline set of
        // instructions would be a variable the report's label does not name.
        for (set, name) in [
            (self.system_prompt.is_some(), "system_prompt"),
            (self.prompt_ref.is_some(), "prompt_ref"),
            (self.schema.is_some(), "schema"),
        ] {
            if set {
                return Err(format!(
                    "`{name}` has no meaning on an agent target, whose instructions are its \
                     `config` files"
                ));
            }
        }
        for (i, path) in config.iter().enumerate() {
            validate_config_path(path)?;
            if config[..i].contains(path) {
                return Err(format!("agent config lists `{path}` twice"));
            }
        }
        if let Some(r) = config_ref {
            validate_git_ref("config_ref", r)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn agent(kind: serde_json::Value) -> BenchTarget {
        serde_json::from_value(json!({ "provider": "claude", "model": "sonnet", "kind": kind }))
            .expect("target")
    }

    #[test]
    fn an_agent_target_round_trips_and_omits_an_absent_config_ref() {
        let t =
            agent(json!({ "type": "agent", "harness": "claude-code", "config": ["CLAUDE.md"] }));
        assert!(t.kind.is_agent());
        assert_eq!(t.kind.as_str(), "agent");
        assert_eq!(t.http_url(), None);
        t.validate_agent().expect("valid");
        let v = serde_json::to_value(&t).unwrap();
        assert_eq!(
            v["kind"],
            json!({ "type": "agent", "harness": "claude-code", "config": ["CLAUDE.md"] })
        );
    }

    #[test]
    fn only_the_harness_this_build_drives_is_accepted() {
        let t = agent(json!({ "type": "agent", "harness": "codex", "config": [] }));
        let e = t.validate_agent().expect_err("codex is not driven yet");
        assert!(e.contains("`codex`") && e.contains("claude-code"), "{e}");
    }

    #[test]
    fn a_config_path_stays_inside_the_checkout() {
        for good in ["CLAUDE.md", ".claude/skills", "docs/agents/review.md"] {
            validate_config_path(good).unwrap_or_else(|e| panic!("{good}: {e}"));
        }
        for bad in [
            "",
            "../CLAUDE.md",
            "a/../../b",
            "/etc/passwd",
            "C:/Users/x",
            ".git/config",
            "sub/.GIT/hooks",
            "a\\b",
            "a//b",
            "./CLAUDE.md",
            " CLAUDE.md",
        ] {
            assert!(
                validate_config_path(bad).is_err(),
                "`{bad}` must be refused"
            );
        }
    }

    #[test]
    fn a_ref_is_never_an_option_or_a_range() {
        for good in [
            "main",
            "HEAD",
            "HEAD~2",
            "v1.2.0",
            "feature/x",
            "a1b2c3d",
            "main@{1}",
        ] {
            validate_git_ref("ref", good).unwrap_or_else(|e| panic!("{good}: {e}"));
        }
        for bad in ["", "--upload-pack=x", "-f", "a..b", "main other", "x;rm"] {
            assert!(
                validate_git_ref("ref", bad).is_err(),
                "`{bad}` must be refused"
            );
        }
    }

    #[test]
    fn inline_instructions_and_duplicates_are_refused_by_name() {
        let mut t =
            agent(json!({ "type": "agent", "harness": "claude-code", "config": ["a", "a"] }));
        assert!(t.validate_agent().unwrap_err().contains("twice"));
        t.kind = TargetKind::Agent {
            harness: HARNESS_CLAUDE_CODE.into(),
            config: vec![],
            config_ref: Some("-x".into()),
        };
        assert!(t.validate_agent().unwrap_err().contains("config_ref"));
        let mut t = agent(json!({ "type": "agent", "harness": "claude-code" }));
        t.system_prompt = Some("be brief".into());
        assert!(t.validate_agent().unwrap_err().contains("system_prompt"));
        let mut t = agent(json!({ "type": "agent", "harness": "claude-code" }));
        t.provider = "openai".into();
        assert!(t
            .validate_agent()
            .unwrap_err()
            .contains("provider `claude`"));
    }

    #[test]
    fn every_other_kind_passes_untouched() {
        let t: BenchTarget =
            serde_json::from_value(json!({ "provider": "openai", "model": "gpt-4o" })).unwrap();
        t.validate_agent()
            .expect("a model target has nothing to check here");
    }
}
