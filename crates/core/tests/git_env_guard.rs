//! Every `git` the workspace starts must be told to forget the repository it was started from.
//!
//! Read as text because the harm is invisible to the test that causes it: run from a hook in a linked
//! worktree, `git init` in a scratch directory succeeds, and it is the developer's repository that
//! changed. See [`lighttrack_core::git_env`].

use std::path::{Path, PathBuf};

const SPAWN: &str = "Command::new(\"git\")";
/// The removal must be this close to the spawn, so that one guarded spawn does not vouch for another
/// in the same file.
const WITHIN_LINES: usize = 10;

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).expect("readable directory") {
        let path = entry.expect("directory entry").path();
        if path.is_dir() {
            if path.file_name().is_some_and(|n| n != "target") {
                rust_files(&path, out);
            }
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

fn unguarded(text: &str) -> Vec<usize> {
    let lines: Vec<&str> = text.lines().collect();
    let guarded = |i: usize| {
        lines[i..lines.len().min(i + WITHIN_LINES)]
            .iter()
            .any(|l| l.contains("GIT_REPO_ENV"))
    };
    (0..lines.len())
        .filter(|&i| lines[i].contains(SPAWN) && !guarded(i))
        .map(|i| i + 1)
        .collect()
}

#[test]
fn every_git_spawn_drops_the_inherited_repository() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut files = Vec::new();
    rust_files(&crates, &mut files);
    let me = Path::new(file!()).file_name().expect("file name");
    let mut spawns = 0;
    let mut bad = Vec::new();
    for f in files.iter().filter(|f| f.file_name() != Some(me)) {
        let text = std::fs::read_to_string(f).expect("utf-8 source");
        spawns += text.matches(SPAWN).count();
        bad.extend(
            unguarded(&text)
                .iter()
                .map(|n| format!("{}:{n}", f.display())),
        );
    }
    assert!(
        spawns >= 4,
        "found only {spawns} git spawns: is this reading the crates?"
    );
    assert!(
        bad.is_empty(),
        "these start git without removing lighttrack_core::git_env::GIT_REPO_ENV, so from a git hook \
         they act on the developer's repository: {bad:#?}"
    );
}

#[test]
fn the_guard_sees_a_bare_spawn() {
    let bare = "let out = Command::new(\"git\")\n    .arg(\"-C\")\n    .output();\n";
    assert_eq!(unguarded(bare), [1]);
    let held =
        "let mut c = Command::new(\"git\");\nfor k in GIT_REPO_ENV {\n    c.env_remove(k);\n}\n";
    assert!(unguarded(held).is_empty());
}
