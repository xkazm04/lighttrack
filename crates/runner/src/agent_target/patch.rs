//! What the harness changed, as a patch — the candidate an agent target is scored on.
//!
//! The patch is the difference between two **trees**: the workspace as the harness found it (the
//! task's ref with the target's config laid over it) and as it left it. Each tree is taken with
//! `git add -A` + `git write-tree`, which is what makes three things true at once:
//!
//! - a **new file** is in the patch (a plain `git diff` shows tracked files only);
//! - the **config overlay is not** — it is in both trees, so it cancels out;
//! - line endings are the repository's, not the host's: both sides are normalised blobs, so a
//!   Windows checkout and a Linux one yield the same patch.
//!
//! Ignored files are in neither tree. That is deliberate — a dependency directory the harness
//! installed is not its answer — and it means a task whose answer is an ignored file cannot be
//! scored this way.
//!
//! The config paths are also excluded from the diff itself: a harness that rewrites its own
//! instructions has not changed the product, and a hunk against an overlaid file would not apply
//! to the task's ref, which is what the check starts from.

use std::path::Path;

use super::workspace::git;

/// Stage everything and name the resulting tree. Leaves the index staged; the workspace is
/// disposable and nothing else reads it.
pub(crate) fn snapshot(tree: &Path) -> Result<String, String> {
    git(tree, &["add", "-A"])?;
    Ok(git(tree, &["write-tree"])?.trim().to_string())
}

/// The binary-safe patch from tree `before` to tree `after`, without the `config` paths. Empty
/// when the harness changed nothing — which is a candidate too (it fails any check worth having).
pub(crate) fn between(
    tree: &Path,
    before: &str,
    after: &str,
    config: &[String],
) -> Result<String, String> {
    let excludes: Vec<String> = config
        .iter()
        .map(|p| format!(":(exclude,literal){p}"))
        .collect();
    let mut args = vec![
        "diff",
        "--binary",
        "--no-color",
        "--no-ext-diff",
        // A rename is written as a delete and an add, so the patch applies with any tool.
        "--no-renames",
        before,
        after,
        "--",
        ".",
    ];
    args.extend(excludes.iter().map(String::as_str));
    git(tree, &args)
}
