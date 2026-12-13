//! A local cache of fetched issue text, so a second `lt demo` (or `--reset`) costs no GitHub
//! requests: unauthenticated, GitHub allows 60 an hour and one demo spends 36. The text stays on
//! the user's own machine — nothing here is redistributed — and an entry is only served while its
//! `updated_at` still matches the pack, so an edited issue is fetched (and skipped) as before.

use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use super::github::Fetched;
use super::pack::Item;

/// `LIGHTTRACK_CACHE_DIR`, else the platform cache dir: `%LOCALAPPDATA%\lighttrack` on Windows,
/// `$XDG_CACHE_HOME/lighttrack` or `~/.cache/lighttrack` elsewhere. `None` disables caching.
pub(crate) fn root() -> Option<PathBuf> {
    let env = |k: &str| {
        std::env::var_os(k)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    if let Some(p) = env("LIGHTTRACK_CACHE_DIR") {
        return Some(p);
    }
    if cfg!(windows) {
        return env("LOCALAPPDATA").map(|p| p.join("lighttrack").join("cache"));
    }
    env("XDG_CACHE_HOME")
        .map(|p| p.join("lighttrack"))
        .or_else(|| env("HOME").map(|p| p.join(".cache").join("lighttrack")))
}

fn path(root: &Path, repo: &str, id: &str) -> PathBuf {
    let safe = |s: &str| -> String {
        s.chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' || c == '.' {
                    c
                } else {
                    '_'
                }
            })
            .collect()
    };
    root.join("issues")
        .join(safe(repo))
        .join(format!("{}.json", safe(id)))
}

/// The cached text for `item`, only when it was cached at the pack's `updated_at`.
pub(crate) fn get(root: &Path, repo: &str, item: &Item) -> Option<Fetched> {
    let raw = std::fs::read_to_string(path(root, repo, &item.id)).ok()?;
    let v: Value = serde_json::from_str(&raw).ok()?;
    let s = |k: &str| v.get(k).and_then(Value::as_str).map(str::to_string);
    let updated_at = s("updated_at")?;
    (updated_at.trim() == item.updated_at.trim()).then(|| Fetched::Issue {
        title: s("title").unwrap_or_default(),
        body: s("body").unwrap_or_default(),
        updated_at,
    })
}

/// Best effort: a cache that cannot be written only costs the next run its requests.
pub(crate) fn put(root: &Path, repo: &str, id: &str, title: &str, body: &str, updated_at: &str) {
    let p = path(root, repo, id);
    if let Some(dir) = p.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let v = json!({ "title": title, "body": body, "updated_at": updated_at });
    let _ = std::fs::write(p, v.to_string());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: &str, updated_at: &str) -> Item {
        Item {
            id: id.into(),
            updated_at: updated_at.into(),
            kind: "bug".into(),
            sigs: vec!["node".into()],
        }
    }

    #[test]
    fn an_entry_is_served_only_at_the_packs_updated_at() {
        let root = std::env::temp_dir().join(format!("lt-demo-cache-{}", std::process::id()));
        put(
            &root,
            "kubernetes/kubernetes",
            "7",
            "t",
            "b",
            "2026-11-01T00:00:00Z",
        );
        assert!(matches!(
            get(&root, "kubernetes/kubernetes", &item("7", "2026-11-01T00:00:00Z")),
            Some(Fetched::Issue { ref body, .. }) if body == "b"
        ));
        // Edited since it was cached: not served, so the fetch path sees the edit and skips it.
        assert!(get(
            &root,
            "kubernetes/kubernetes",
            &item("7", "2026-12-01T00:00:00Z")
        )
        .is_none());
        assert!(get(
            &root,
            "kubernetes/kubernetes",
            &item("8", "2026-11-01T00:00:00Z")
        )
        .is_none());
        // Path segments are sanitized: a hostile id cannot escape the cache root.
        assert!(path(&root, "a/b", "../../x").starts_with(root.join("issues")));
        let _ = std::fs::remove_dir_all(&root);
    }
}
