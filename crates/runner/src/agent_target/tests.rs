//! The workspace's lifetime, the config overlay, and the patch — against a real git repository in
//! a temp directory, with no harness involved.

use std::path::PathBuf;

use super::fake::{read, Fixture};
use super::patch;
use super::workspace::{git, resolve_commit, toplevel, ConfigSource, Workspace};

fn head(fx: &Fixture) -> String {
    resolve_commit(&fx.repo(), "ref", "HEAD").expect("HEAD")
}

#[test]
fn a_workspace_is_a_detached_checkout_of_the_ref_and_is_gone_when_dropped() {
    let fx = Fixture::new();
    let base = head(&fx);
    fx.write("src/lib.txt", "moved on\n");
    fx.commit("later");

    let ws = Workspace::create(&fx.repo(), &base).expect("workspace");
    let path = ws.path().to_path_buf();
    // The task's ref, not the repository's current HEAD — and detached, so no branch is created.
    assert_eq!(read(&path, "src/lib.txt"), "one\ntwo\n");
    assert_eq!(git(&path, &["rev-parse", "HEAD"]).unwrap().trim(), base);
    assert!(git(&path, &["symbolic-ref", "-q", "HEAD"]).is_err());
    assert_eq!(fx.worktrees(), 2);
    assert_eq!(
        git(&fx.repo(), &["branch", "--list"])
            .unwrap()
            .lines()
            .count(),
        1
    );

    drop(ws);
    assert!(!path.exists(), "the checkout is deleted");
    assert!(
        !path.parent().unwrap().exists(),
        "and the directory that held it"
    );
    assert_eq!(fx.worktrees(), 1, "and git no longer knows of it");
    assert!(
        git(&fx.repo(), &["worktree", "prune", "--dry-run", "--verbose"])
            .unwrap()
            .trim()
            .is_empty(),
        "nothing is left for a prune to find"
    );
}

#[test]
fn a_workspace_is_removed_when_the_run_inside_it_panics() {
    let fx = Fixture::new();
    let (repo, base) = (fx.repo(), head(&fx));
    let seen: std::sync::Mutex<Option<PathBuf>> = std::sync::Mutex::new(None);
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let ws = Workspace::create(&repo, &base).expect("workspace");
        *seen.lock().unwrap() = Some(ws.path().to_path_buf());
        panic!("the harness call blew up");
    }));
    assert!(result.is_err());
    let path = seen
        .lock()
        .unwrap()
        .clone()
        .expect("the workspace was created");
    assert!(!path.exists(), "unwinding dropped the workspace");
    assert_eq!(fx.worktrees(), 1);
}

#[test]
fn a_ref_that_names_no_commit_is_a_named_error_and_leaves_nothing() {
    let fx = Fixture::new();
    let e = resolve_commit(&fx.repo(), "ref", "no-such-branch").expect_err("unknown ref");
    assert!(e.contains("`ref` = `no-such-branch`"), "{e}");
    assert!(resolve_commit(&fx.repo(), "ref", "--upload-pack=x").is_err());
    // A commit-ish git itself rejects at `worktree add`: the half-made directory is cleaned up.
    assert!(Workspace::create(&fx.repo(), "0000000000000000000000000000000000000000").is_err());
    assert_eq!(fx.worktrees(), 1);
    assert!(toplevel(&std::env::temp_dir().join("lt-no-such-dir")).is_err());
}

#[test]
fn the_working_tree_overlay_replaces_each_listed_path_with_what_is_on_disk_now() {
    let fx = Fixture::new();
    fx.write(".claude/skills/old/SKILL.md", "old skill\n");
    let base = fx.commit("a skill");
    // Uncommitted: a rewritten CLAUDE.md, the old skill deleted, a new one added.
    fx.write("CLAUDE.md", "WORKING-TREE config\n");
    std::fs::remove_dir_all(fx.repo().join(".claude/skills/old")).unwrap();
    fx.write(".claude/skills/new/SKILL.md", "new skill\n");

    let ws = Workspace::create(&fx.repo(), &base).expect("workspace");
    assert_eq!(
        read(ws.path(), "CLAUDE.md"),
        "GOOD config\n",
        "the ref's own, before the overlay"
    );
    let config = vec!["CLAUDE.md".to_string(), ".claude/skills".to_string()];
    ws.overlay(&config, ConfigSource::WorkingTree)
        .expect("overlay");
    assert_eq!(read(ws.path(), "CLAUDE.md"), "WORKING-TREE config\n");
    assert_eq!(
        read(ws.path(), ".claude/skills/new/SKILL.md"),
        "new skill\n"
    );
    assert!(
        !ws.path().join(".claude/skills/old").exists(),
        "replaced, not merged: a skill the target dropped does not linger from the ref"
    );

    let e = ws
        .overlay(&["AGENTS.md".to_string()], ConfigSource::WorkingTree)
        .expect_err("a listed file that does not exist");
    assert!(e.contains("`AGENTS.md` is not in the working tree"), "{e}");
    assert!(ws
        .overlay(&["../escape".to_string()], ConfigSource::WorkingTree)
        .is_err());
}

#[test]
fn a_config_ref_overlay_reads_the_files_from_that_commit() {
    let fx = Fixture::new();
    let old = head(&fx);
    fx.write("CLAUDE.md", "NEWER config\n");
    fx.write("docs/agent.md", "only at the newer commit\n");
    let newer = fx.commit("newer config");
    // The working tree moves on again; a pinned target must not see it.
    fx.write("CLAUDE.md", "uncommitted\n");

    let ws = Workspace::create(&fx.repo(), &newer).expect("workspace");
    ws.overlay(&["CLAUDE.md".to_string()], ConfigSource::Commit(&old))
        .expect("overlay from the old commit");
    assert_eq!(read(ws.path(), "CLAUDE.md"), "GOOD config\n");

    let e = ws
        .overlay(&["docs/agent.md".to_string()], ConfigSource::Commit(&old))
        .expect_err("the file does not exist at that commit");
    assert!(e.contains("`docs/agent.md` is not at `config_ref`"), "{e}");
}

/// The patch is the harness's change and only that: new files in, overlay and ignored files out,
/// and it applies to a clean checkout of the same ref — which is what a check does with it.
#[test]
fn the_patch_carries_new_files_and_edits_but_not_the_overlay_and_applies_to_the_ref() {
    let fx = Fixture::new();
    fx.write("old.txt", "to be deleted\n");
    let base = fx.commit("a file to delete");
    fx.write("CLAUDE.md", "WORKING-TREE config\n");
    let config = vec!["CLAUDE.md".to_string()];

    let ws = Workspace::create(&fx.repo(), &base).expect("workspace");
    ws.overlay(&config, ConfigSource::WorkingTree)
        .expect("overlay");
    let before = patch::snapshot(ws.path()).expect("before");
    assert_eq!(
        patch::between(ws.path(), &before, &before, &config).unwrap(),
        "",
        "a harness that changes nothing leaves an empty patch"
    );

    // What a harness might do: edit, add (text and binary), delete, touch its own config, and
    // leave build output in an ignored directory.
    std::fs::write(ws.path().join("src/lib.txt"), "one\ntwo\nthree\n").unwrap();
    std::fs::create_dir_all(ws.path().join("src/new")).unwrap();
    std::fs::write(ws.path().join("src/new/mod.txt"), "brand new\n").unwrap();
    std::fs::write(ws.path().join("blob.bin"), [0u8, 159, 146, 150, 0, 255]).unwrap();
    std::fs::remove_file(ws.path().join("old.txt")).unwrap();
    std::fs::write(ws.path().join("CLAUDE.md"), "rewritten by the harness\n").unwrap();
    std::fs::create_dir_all(ws.path().join("ignored")).unwrap();
    std::fs::write(ws.path().join("ignored/cache.txt"), "junk\n").unwrap();

    let after = patch::snapshot(ws.path()).expect("after");
    let p = patch::between(ws.path(), &before, &after, &config).expect("patch");
    assert!(p.contains("+three"), "{p}");
    assert!(
        p.contains("b/src/new/mod.txt") && p.contains("+brand new"),
        "an untracked file: {p}"
    );
    assert!(p.contains("GIT binary patch"), "{p}");
    assert!(
        p.contains("deleted file mode") && p.contains("a/old.txt"),
        "{p}"
    );
    assert!(
        !p.contains("CLAUDE.md"),
        "neither the overlay nor an edit to it: {p}"
    );
    assert!(!p.contains("ignored/"), "{p}");

    // Applied to a clean checkout of the task's ref, it reproduces the harness's tree.
    let clean = Workspace::create(&fx.repo(), &base).expect("second workspace");
    let file = clean.path().parent().unwrap().join("candidate.diff");
    std::fs::write(&file, &p).unwrap();
    git(
        clean.path(),
        &["apply", "--binary", &file.to_string_lossy()],
    )
    .expect("the patch applies");
    assert_eq!(read(clean.path(), "src/lib.txt"), "one\ntwo\nthree\n");
    assert_eq!(read(clean.path(), "src/new/mod.txt"), "brand new\n");
    assert_eq!(
        std::fs::read(clean.path().join("blob.bin")).unwrap(),
        [0u8, 159, 146, 150, 0, 255]
    );
    assert!(!clean.path().join("old.txt").exists());
    assert_eq!(
        read(clean.path(), "CLAUDE.md"),
        "GOOD config\n",
        "the ref's own, untouched"
    );
}
