//! The one condition under which an `edit` action may run a second time.
//!
//! An edit run that was killed, crashed or timed out may have written to the workspace before it
//! stopped, and the cloud's retry ladder (`failed` re-queues until `max_attempts`; a lease lost to a
//! sleeping device re-queues too) knows nothing about that. Re-running on a half-edited tree
//! compounds the damage, so a *re-lease* of an edit task is allowed to proceed only when the
//! workspace is a git checkout with a **clean tree** — the prior attempt left nothing behind to
//! compound. Otherwise the run fails without spawning, saying so, and the operator decides: inspect
//! the workspace, reset it, and re-enqueue (or let the task dead-letter).
//!
//! Limit, stated rather than hidden: a prior attempt that *committed* its edits leaves a clean tree.
//! The check protects against uncommitted residue, not against an action that already finished its
//! work and was killed afterwards.

use std::path::Path;
use std::process::Command;

use lighttrack_core::RelayTask;

/// Variables that locate a repository and silently override `-C`. A process started from a git hook
/// (the pre-push gate) inherits them, so an unscrubbed spawn acts on the hook's repository instead
/// of the workspace it names; see `lighttrack-responder`'s `git.rs` for the 2026-09-19 incident.
const REPO_ENV: &[&str] = &[
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_COMMON_DIR",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_PREFIX",
];

/// A `git` command with the repository-locating environment removed.
fn git_command() -> Command {
    let mut cmd = Command::new("git");
    for k in REPO_ENV {
        cmd.env_remove(k);
    }
    cmd
}

/// Whether this lease is a repeat of an earlier run: it has failed before, or it has been leased
/// before (a device that died mid-run re-leases with `attempts > 1` and no recorded failure).
pub(crate) fn is_re_lease(task: &RelayTask) -> bool {
    task.failures > 0 || task.attempts > 1
}

/// `Ok` when the edit may run; `Err` is the report text for a refusal.
pub(crate) fn allow_edit_retry(task: &RelayTask, workspace: &Path) -> Result<(), String> {
    if !is_re_lease(task) {
        return Ok(());
    }
    let refuse = |why: String| {
        format!(
            "edit retry refused: this task ran before, and that run's side effects MAY have been \
             applied to the workspace. A re-run needs a clean git tree ({why}). Inspect or reset the \
             workspace, then re-enqueue the task."
        )
    };
    let out = git_command()
        .arg("-C")
        .arg(workspace)
        .args(["status", "--porcelain"])
        .output()
        .map_err(|e| refuse(format!("could not run git: {e}")))?;
    if !out.status.success() {
        return Err(refuse(
            "the workspace is not a readable git checkout".into(),
        ));
    }
    let dirty = String::from_utf8_lossy(&out.stdout);
    match dirty.lines().count() {
        0 => Ok(()),
        n => Err(refuse(format!("{n} uncommitted change(s) present"))),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn task(attempts: u32, failures: u32) -> RelayTask {
        serde_json::from_value(json!({
            "id": "t", "project_id": "p", "action_type": "a/b",
            "attempts": attempts, "failures": failures
        }))
        .unwrap()
    }

    fn git(dir: &Path, args: &[&str]) {
        let ok = git_command()
            .arg("-C")
            .arg(dir)
            .args(args)
            .status()
            .unwrap()
            .success();
        assert!(ok, "git {args:?}");
    }

    fn repo() -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        git(d.path(), &["init", "-q"]);
        d
    }

    #[test]
    fn a_first_run_is_never_gated_so_the_gate_costs_nothing_on_the_happy_path() {
        let plain = tempfile::tempdir().unwrap(); // not even a repo
        assert!(allow_edit_retry(&task(1, 0), plain.path()).is_ok());
    }

    #[test]
    fn a_re_lease_needs_a_clean_checkout() {
        let d = repo();
        for t in [task(2, 0), task(1, 1), task(3, 2)] {
            assert!(allow_edit_retry(&t, d.path()).is_ok(), "clean tree");
        }
        std::fs::write(d.path().join("half-written.rs"), "fn").unwrap();
        for t in [task(2, 0), task(1, 1)] {
            let err = allow_edit_retry(&t, d.path()).unwrap_err();
            assert!(err.contains("MAY have been applied"), "{err}");
            assert!(err.contains("1 uncommitted change"), "{err}");
        }
    }

    #[test]
    fn an_unverifiable_workspace_is_refused_not_assumed_clean() {
        let plain = tempfile::tempdir().unwrap();
        let err = allow_edit_retry(&task(2, 0), plain.path()).unwrap_err();
        assert!(err.contains("not a readable git checkout"), "{err}");
    }
}
