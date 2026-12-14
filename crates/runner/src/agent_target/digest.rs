//! What an agent target **is**: the content of its config files (track residue, M32).
//!
//! A label is what an operator called a target; it survives an edit to `CLAUDE.md` unchanged, and a
//! run keyed by it would pair today's instructions against a baseline earned by yesterday's. So an
//! agent target is keyed by `agent:<harness>@<digest>`, where the digest is over the files the
//! workspace overlay puts in front of the harness: edit one and the target is a new one, with no
//! history to inherit.
//!
//! Layout: [`digest`] is the pure function (paths and bytes in, twelve hex out); [`read`] is the
//! two places the bytes can come from — the working tree, or a commit — and reads exactly the file
//! set [`super::workspace::Workspace::overlay`] lays down from the same source.

use std::path::Path;

use sha2::{Digest, Sha256};

use super::workspace::{git_bytes, ConfigSource};

/// Hex characters of the sha256 kept in an identity. 48 bits: enough that two configs of one
/// benchmark do not meet by accident, short enough to read in a table.
pub(crate) const DIGEST_HEX: usize = 12;

/// How a file missing from a commit is worded; the pre-flight completes it with the ref's name.
pub(crate) const AT_CONFIG_REF: &str = "at config_ref";

/// A directory nested deeper than this is a link cycle, not a config.
const MAX_DEPTH: u32 = 32;

/// One config file: its repository-relative, forward-slashed path and its bytes as read.
pub(crate) type ConfigFile = (String, Vec<u8>);

/// The digest of a set of config files: the first [`DIGEST_HEX`] hex characters of a sha256 over
/// every file's path and normalised bytes, in path order.
///
/// - **Order** is the sorted path, never the order the files were listed or walked in.
/// - **Line endings** are normalised (`\r\n` → `\n`), so the same file read from a CRLF working
///   tree and from the LF blob git stores is one config, not two.
/// - **Framing** is `path, 0x00, length, bytes`: without the length, moving a line from the end of
///   one file to the start of the next would hash the same.
pub(crate) fn digest(files: &[ConfigFile]) -> String {
    let mut sorted: Vec<&ConfigFile> = files.iter().collect();
    sorted.sort_by(|a, b| a.0.cmp(&b.0));
    // A file reached through two listed paths (a directory and a file inside it) is one file.
    sorted.dedup_by(|a, b| a.0 == b.0);
    let mut h = Sha256::new();
    for (path, bytes) in sorted {
        let body = normalise(bytes);
        h.update(path.as_bytes());
        h.update([0u8]);
        h.update((body.len() as u64).to_le_bytes());
        h.update(&body);
    }
    let hex: String = h.finalize().iter().map(|b| format!("{b:02x}")).collect();
    hex[..DIGEST_HEX].to_string()
}

fn normalise(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    for (i, b) in bytes.iter().enumerate() {
        if *b == b'\r' && bytes.get(i + 1) == Some(&b'\n') {
            continue;
        }
        out.push(*b);
    }
    out
}

/// The identity of an agent target: its harness and what that harness was told.
pub(crate) fn identity(harness: &str, digest: &str) -> String {
    format!("agent:{harness}@{digest}")
}

/// The digest of `config` as `from` holds it in `repo`.
pub(crate) fn of(repo: &Path, config: &[String], from: ConfigSource<'_>) -> Result<String, String> {
    read(repo, config, from).map(|files| digest(&files))
}

/// Every file under the listed `config` paths, read from `from`. A listed path that is not there
/// is an error naming it — a digest over "whatever was found" would be an identity for a config
/// nobody wrote.
pub(crate) fn read(
    repo: &Path,
    config: &[String],
    from: ConfigSource<'_>,
) -> Result<Vec<ConfigFile>, String> {
    let mut files = Vec::new();
    for path in config {
        match from {
            ConfigSource::WorkingTree => {
                let src = repo.join(path);
                if !src.exists() {
                    return Err(format!(
                        "agent config `{path}` is not in the working tree of {}",
                        repo.display()
                    ));
                }
                walk(&src, path, 0, &mut files)
                    .map_err(|e| format!("reading agent config `{path}`: {e}"))?;
            }
            ConfigSource::Commit(sha) => from_commit(repo, sha, path, &mut files)?,
        }
    }
    Ok(files)
}

/// A file, or a directory walked in name order — the same set `copy_tree` copies.
fn walk(src: &Path, rel: &str, depth: u32, out: &mut Vec<ConfigFile>) -> std::io::Result<()> {
    if depth > MAX_DEPTH {
        return Err(std::io::Error::other(
            "nested more than 32 directories deep",
        ));
    }
    if !std::fs::metadata(src)?.is_dir() {
        out.push((rel.to_string(), std::fs::read(src)?));
        return Ok(());
    }
    let mut names: Vec<String> = std::fs::read_dir(src)?
        .map(|e| e.map(|e| e.file_name().to_string_lossy().into_owned()))
        .collect::<std::io::Result<_>>()?;
    names.sort();
    for name in names {
        walk(&src.join(&name), &format!("{rel}/{name}"), depth + 1, out)?;
    }
    Ok(())
}

/// The blobs `git checkout <sha> -- <path>` would write, read from the object store: no checkout,
/// no end-of-line conversion, nothing touched.
fn from_commit(
    repo: &Path,
    sha: &str,
    path: &str,
    out: &mut Vec<ConfigFile>,
) -> Result<(), String> {
    let missing = || format!("agent config `{path}` does not exist {AT_CONFIG_REF}");
    let listing =
        git_bytes(repo, &["ls-tree", "-r", "-z", sha, "--", path]).map_err(|_| missing())?;
    let mut found = false;
    for entry in listing.split(|b| *b == 0).filter(|e| !e.is_empty()) {
        // `<mode> <type> <oid>\t<path>`
        let entry = String::from_utf8_lossy(entry);
        let (meta, file) = entry.split_once('\t').ok_or_else(missing)?;
        let mut meta = meta.split(' ');
        let (kind, oid) = (meta.nth(1), meta.next());
        let (Some(kind), Some(oid)) = (kind, oid) else {
            return Err(missing());
        };
        // `ls-tree` matches by prefix; `CLAUDE.md` must not take `CLAUDE.md.bak/x` with it.
        if file != path && !file.starts_with(&format!("{path}/")) {
            continue;
        }
        let bytes = match kind {
            "blob" => git_bytes(repo, &["cat-file", "blob", oid])
                .map_err(|e| format!("reading agent config `{file}` {AT_CONFIG_REF}: {e}"))?,
            // A submodule has no bytes here; the commit it pins is what the config says.
            _ => oid.as_bytes().to_vec(),
        };
        out.push((file.to_string(), bytes));
        found = true;
    }
    if found {
        Ok(())
    } else {
        Err(missing())
    }
}
