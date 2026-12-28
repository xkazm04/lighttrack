//! The throwaway checkout one `(task, target)` cell runs in, and the guarantee that it is gone
//! afterwards.
//!
//! A workspace is a **detached git worktree** of the repository the runner was started in, at the
//! case's `ref`, under the system temp directory. A worktree rather than a clone because it is
//! created in the time it takes to write the files, shares the object store (so a `config_ref`
//! resolves with no fetch), and is registered with the repository — which is also the cost: a
//! worktree that is merely deleted leaves an entry behind. [`Workspace`]'s `Drop` therefore
//! removes it through git, deletes the directory, and prunes, on every exit path including a
//! panic in the harness call.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;

use lighttrack_core::agent_target::{validate_config_path, validate_git_ref};
use lighttrack_core::git_env::GIT_REPO_ENV;

/// `git worktree add/remove/prune` rewrite the repository's shared `worktrees/` administration.
/// Cells run concurrently under `--jobs`, so those three are serialised; the harness runs, which
/// are the slow part, are not.
static GIT_ADMIN: Mutex<()> = Mutex::new(());

/// Where a target's config files are read from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ConfigSource<'a> {
    /// The repository's working tree, uncommitted edits included — "the config I have right now".
    WorkingTree,
    /// A commit (already resolved to a sha) — the `config_ref` of a target.
    Commit(&'a str),
}

/// Run `git` in `dir`. `Err` carries the command and git's own words.
pub(crate) fn git(dir: &Path, args: &[&str]) -> Result<String, String> {
    git_bytes(dir, args).map(|out| String::from_utf8_lossy(&out).into_owned())
}

/// [`git`], with stdout exactly as git wrote it — a blob is bytes, not text.
pub(crate) fn git_bytes(dir: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
    let mut cmd = Command::new("git");
    for k in GIT_REPO_ENV {
        cmd.env_remove(k);
    }
    let out = cmd
        .arg("-C")
        .arg(dir)
        // Never wait on a credential or editor prompt nobody will answer.
        .env("GIT_TERMINAL_PROMPT", "0")
        .args(["-c", "core.quotepath=off", "-c", "core.safecrlf=false"])
        .args(args)
        .output()
        .map_err(|e| format!("could not start `git`: {e}"))?;
    if out.status.success() {
        return Ok(out.stdout);
    }
    Err(format!(
        "`git {}` failed: {}",
        args.join(" "),
        String::from_utf8_lossy(&out.stderr).trim()
    ))
}

/// The root of the checkout `dir` sits in.
pub(crate) fn toplevel(dir: &Path) -> Result<PathBuf, String> {
    let out = git(dir, &["rev-parse", "--show-toplevel"])
        .map_err(|e| format!("{} is not inside a git checkout ({e})", dir.display()))?;
    Ok(PathBuf::from(out.trim()))
}

/// The commit `git_ref` names in `repo`. `what` is the spec key, for the error.
pub(crate) fn resolve_commit(repo: &Path, what: &str, git_ref: &str) -> Result<String, String> {
    validate_git_ref(what, git_ref)?;
    let spec = format!("{git_ref}^{{commit}}");
    git(repo, &["rev-parse", "--verify", "--quiet", &spec])
        .map(|s| s.trim().to_string())
        .map_err(|_| format!("`{what}` = `{git_ref}` does not name a commit in this repository"))
}

/// One throwaway worktree. Removed when dropped.
#[derive(Debug)]
pub(crate) struct Workspace {
    repo: PathBuf,
    /// The temp directory this workspace owns; the worktree is `root/w`.
    root: PathBuf,
    tree: PathBuf,
}

impl Workspace {
    /// A detached worktree of `repo` at `commit`.
    pub(crate) fn create(repo: &Path, commit: &str) -> Result<Self, String> {
        let root = std::env::temp_dir().join(format!(
            "lt-agent-{}-{}",
            std::process::id(),
            lighttrack_core::new_id()
        ));
        std::fs::create_dir_all(&root)
            .map_err(|e| format!("creating workspace {}: {e}", root.display()))?;
        // Built before the worktree exists, so a failed `add` is cleaned up by the same `Drop`.
        let ws = Workspace {
            repo: repo.to_path_buf(),
            tree: root.join("w"),
            root,
        };
        let tree = ws.tree.to_string_lossy().into_owned();
        let _admin = GIT_ADMIN.lock().unwrap_or_else(|p| p.into_inner());
        git(
            repo,
            &["worktree", "add", "--detach", "--quiet", &tree, commit],
        )?;
        Ok(ws)
    }

    pub(crate) fn path(&self) -> &Path {
        &self.tree
    }

    /// Put the target's config files in place. Each listed path is **replaced**, not merged: what
    /// the task's ref carried there is removed first, so the harness reads exactly the target's
    /// version and a file the target deleted does not linger.
    pub(crate) fn overlay(&self, config: &[String], from: ConfigSource<'_>) -> Result<(), String> {
        for path in config {
            validate_config_path(path)?;
            let dst = self.tree.join(path);
            remove_path(&dst).map_err(|e| format!("clearing `{path}` in the workspace: {e}"))?;
            match from {
                ConfigSource::WorkingTree => {
                    let src = self.repo.join(path);
                    if !src.exists() {
                        return Err(format!(
                            "agent config `{path}` is not in the working tree of {}",
                            self.repo.display()
                        ));
                    }
                    copy_tree(&src, &dst, 0)
                        .map_err(|e| format!("copying agent config `{path}`: {e}"))?;
                }
                ConfigSource::Commit(sha) => {
                    git(
                        &self.tree,
                        &["--literal-pathspecs", "checkout", sha, "--", path],
                    )
                    .map_err(|e| format!("agent config `{path}` is not at `config_ref` ({e})"))?;
                }
            }
        }
        Ok(())
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        let _admin = GIT_ADMIN.lock().unwrap_or_else(|p| p.into_inner());
        let tree = self.tree.to_string_lossy().into_owned();
        // Best effort, in this order: git forgets the worktree, the directory goes, and a prune
        // clears the registration if the first step could not (a half-created worktree).
        let _ = git(&self.repo, &["worktree", "remove", "--force", &tree]);
        let mut gone = !self.root.exists();
        // A just-exited child can hold a handle for a moment on Windows.
        for attempt in 0..5 {
            if gone {
                break;
            }
            if attempt > 0 {
                std::thread::sleep(std::time::Duration::from_millis(200));
            }
            gone = std::fs::remove_dir_all(&self.root).is_ok() || !self.root.exists();
        }
        let _ = git(&self.repo, &["worktree", "prune"]);
        if !gone {
            // Not silent: a leftover checkout is exactly what this type promises not to leave.
            eprintln!(
                "  warning: could not remove agent workspace {}; delete it by hand",
                self.root.display()
            );
        }
    }
}

fn remove_path(p: &Path) -> std::io::Result<()> {
    match std::fs::symlink_metadata(p) {
        Err(_) => Ok(()),
        Ok(m) if m.is_dir() => std::fs::remove_dir_all(p),
        Ok(_) => std::fs::remove_file(p),
    }
}

/// Copy a file or a directory tree. Depth-capped so a link cycle ends as an error, not a hang.
fn copy_tree(src: &Path, dst: &Path, depth: u32) -> std::io::Result<()> {
    if depth > 32 {
        return Err(std::io::Error::other(
            "nested more than 32 directories deep",
        ));
    }
    if std::fs::metadata(src)?.is_dir() {
        std::fs::create_dir_all(dst)?;
        for entry in std::fs::read_dir(src)? {
            let entry = entry?;
            copy_tree(&entry.path(), &dst.join(entry.file_name()), depth + 1)?;
        }
        return Ok(());
    }
    if let Some(parent) = dst.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::copy(src, dst).map(|_| ())
}
