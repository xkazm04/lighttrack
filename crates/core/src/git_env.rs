//! The variables that make `git -C <dir>` act on a repository other than `<dir>`.

/// Remove every one of these from a spawned `git`.
///
/// They override `-C` and the working directory. Git sets `GIT_DIR` for the hooks it runs in a linked
/// worktree, so whatever a hook starts inherits it: twice (2026-09-19 and 2026-12-28) the pre-push gate ran
/// a test whose `git init` and `git commit` in a scratch directory went to the real repository
/// instead, set `core.bare`, replaced the author, and committed fixtures onto the branch being pushed.
/// `tests/git_env_guard.rs` holds every spawn in the workspace to this list.
pub const GIT_REPO_ENV: &[&str] = &[
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_COMMON_DIR",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_PREFIX",
];
