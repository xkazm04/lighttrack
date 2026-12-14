//! The digest behind an agent target's identity: what moves it, what does not, and that the two
//! places a config can be read from agree.

use super::digest::{digest, identity, of, read, ConfigFile, DIGEST_HEX};
use super::fake::Fixture;
use super::workspace::ConfigSource;

fn f(path: &str, body: &str) -> ConfigFile {
    (path.to_string(), body.as_bytes().to_vec())
}

#[test]
fn the_digest_is_twelve_hex_and_ignores_listing_order() {
    let a = digest(&[
        f("CLAUDE.md", "be terse\n"),
        f(".claude/skills/x.md", "x\n"),
    ]);
    let b = digest(&[
        f(".claude/skills/x.md", "x\n"),
        f("CLAUDE.md", "be terse\n"),
    ]);
    assert_eq!(a, b);
    assert_eq!(a.len(), DIGEST_HEX);
    assert!(a.chars().all(|c| c.is_ascii_hexdigit()), "{a}");
    assert_eq!(
        identity("claude-code", &a),
        format!("agent:claude-code@{a}")
    );
    // The same file reached twice is one file.
    assert_eq!(
        digest(&[f("CLAUDE.md", "be terse\n"), f("CLAUDE.md", "be terse\n")]),
        digest(&[f("CLAUDE.md", "be terse\n")])
    );
}

#[test]
fn line_endings_do_not_make_a_new_config() {
    let lf = digest(&[f("CLAUDE.md", "one\ntwo\n")]);
    assert_eq!(lf, digest(&[f("CLAUDE.md", "one\r\ntwo\r\n")]));
    // A carriage return that is not a line ending is content.
    assert_ne!(lf, digest(&[f("CLAUDE.md", "one\rtwo\n")]));
}

#[test]
fn any_change_to_any_listed_file_changes_the_digest() {
    let base = digest(&[f("CLAUDE.md", "be terse\n"), f("skills/a.md", "a\n")]);
    for edited in [
        [f("CLAUDE.md", "be verbose\n"), f("skills/a.md", "a\n")],
        [f("CLAUDE.md", "be terse\n"), f("skills/a.md", "b\n")],
        // Renamed, same bytes.
        [f("CLAUDE.md", "be terse\n"), f("skills/b.md", "a\n")],
        // A line moved across the file boundary: the same bytes in the same order.
        [f("CLAUDE.md", "be terse\na\n"), f("skills/a.md", "")],
    ] {
        assert_ne!(base, digest(&edited), "{edited:?}");
    }
    assert_ne!(
        base,
        digest(&[
            f("CLAUDE.md", "be terse\n"),
            f("skills/a.md", "a\n"),
            f("skills/new.md", "")
        ]),
        "an added empty file is a change"
    );
}

#[test]
fn a_missing_file_is_an_error_that_names_it() {
    let fx = Fixture::new();
    let repo = fx.repo();
    let config = ["CLAUDE.md".to_string(), "nope/SKILL.md".to_string()];
    let e = of(&repo, &config, ConfigSource::WorkingTree).unwrap_err();
    assert!(
        e.contains("`nope/SKILL.md`") && e.contains("working tree"),
        "{e}"
    );
    let head = fx.git(&["rev-parse", "HEAD"]).trim().to_string();
    let e = of(&repo, &config, ConfigSource::Commit(&head)).unwrap_err();
    assert!(
        e.contains("`nope/SKILL.md`") && e.contains("config_ref"),
        "{e}"
    );
}

/// The two sources agree on an unedited checkout — CRLF on disk included — and part ways the
/// moment the working tree is edited. A directory is walked, and a path that merely shares a
/// prefix with a listed one is not taken with it.
#[test]
fn the_working_tree_and_the_commit_agree_until_one_is_edited() {
    let fx = Fixture::new();
    fx.write(".claude/skills/b/SKILL.md", "skill b\n");
    fx.write(".claude/skills/a/SKILL.md", "skill a\n");
    fx.write("CLAUDE.md.bak/old.md", "not config\n");
    let head = fx.commit("skills");
    let repo = fx.repo();
    let config = [".claude/skills".to_string(), "CLAUDE.md".to_string()];
    let files = read(&repo, &config, ConfigSource::Commit(&head)).expect("commit");
    let paths: Vec<&str> = files.iter().map(|(p, _)| p.as_str()).collect();
    assert_eq!(
        paths,
        [
            ".claude/skills/a/SKILL.md",
            ".claude/skills/b/SKILL.md",
            "CLAUDE.md"
        ]
    );
    let committed = digest(&files);
    assert_eq!(
        of(&repo, &config, ConfigSource::WorkingTree).as_ref(),
        Ok(&committed)
    );
    // Listed in the other order: the same config.
    let reversed = ["CLAUDE.md".to_string(), ".claude/skills".to_string()];
    assert_eq!(
        of(&repo, &reversed, ConfigSource::WorkingTree).as_ref(),
        Ok(&committed)
    );

    fx.write("CLAUDE.md", "GOOD config\r\n");
    assert_eq!(
        of(&repo, &config, ConfigSource::WorkingTree).as_ref(),
        Ok(&committed),
        "a CRLF checkout of the same file is the same config"
    );
    fx.write(".claude/skills/a/SKILL.md", "skill a, edited\n");
    assert_ne!(
        of(&repo, &config, ConfigSource::WorkingTree).as_ref(),
        Ok(&committed)
    );
    assert_eq!(
        of(&repo, &config, ConfigSource::Commit(&head)),
        Ok(committed)
    );
}
