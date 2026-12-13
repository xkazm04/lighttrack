//! Where the action library lives, and the one-release bridge from its old name.
//!
//! The library used to default to `actions/`, which reads as "GitHub Actions" to anyone browsing
//! the repo root. It is now `relay-actions/`. A device set up before the rename has its private
//! actions in `actions/` and an `agent.toml` that never named the directory, so a plain default
//! change would silently empty its inventory — and an empty inventory means "lease everything"
//! (see inventory.rs), i.e. claim work it can no longer run. Hence the fallback; it applies only
//! to the default, because a directory the operator named is the one they meant.

use std::fmt;
use std::path::Path;

use serde::Deserialize;

pub(crate) const DEFAULT: &str = "relay-actions";
/// The pre-rename default, honoured only as a fallback for it.
pub(crate) const LEGACY: &str = "actions";

/// The configured library root, remembering whether the operator named it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(from = "String")]
pub(crate) struct ActionsDir {
    path: String,
    explicit: bool,
}

impl From<String> for ActionsDir {
    fn from(path: String) -> Self {
        Self {
            path,
            explicit: true,
        }
    }
}

impl Default for ActionsDir {
    fn default() -> Self {
        Self {
            path: DEFAULT.to_string(),
            explicit: false,
        }
    }
}

impl fmt::Display for ActionsDir {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.path)
    }
}

impl ActionsDir {
    pub(crate) fn as_str(&self) -> &str {
        &self.path
    }

    /// Swap the default for the legacy `actions/` when only the latter exists under `base` (the
    /// directory relative paths resolve against — the process's cwd in production). Returns the
    /// deprecation warning to print when it did.
    pub(crate) fn resolve_legacy(&mut self, base: &Path) -> Option<String> {
        if self.explicit || base.join(&self.path).exists() || !base.join(LEGACY).is_dir() {
            return None;
        }
        self.path = LEGACY.to_string();
        Some(format!(
            "using the legacy action library '{LEGACY}/' because '{DEFAULT}/' does not exist — \
             the default was renamed; move the folder to '{DEFAULT}/' or set \
             actions_dir = \"{LEGACY}\" in agent.toml. This fallback will be removed."
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_falls_back_to_legacy_only_when_default_is_missing() {
        let dir = tempfile::tempdir().unwrap();

        // Neither exists: keep the new default (its absence is reported by the banner).
        let mut d = ActionsDir::default();
        assert_eq!(d.resolve_legacy(dir.path()), None);
        assert_eq!(d.as_str(), DEFAULT);

        // Only the legacy one exists: an existing device keeps its library, with a warning.
        std::fs::create_dir(dir.path().join(LEGACY)).unwrap();
        let mut d = ActionsDir::default();
        let warning = d.resolve_legacy(dir.path()).expect("warns on fallback");
        assert!(
            warning.contains(DEFAULT) && warning.contains("renamed"),
            "{warning}"
        );
        assert_eq!(d.as_str(), LEGACY);

        // Both exist: the new name wins, silently.
        std::fs::create_dir(dir.path().join(DEFAULT)).unwrap();
        let mut d = ActionsDir::default();
        assert_eq!(d.resolve_legacy(dir.path()), None);
        assert_eq!(d.as_str(), DEFAULT);
    }

    #[test]
    fn explicit_config_never_falls_back() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join(LEGACY)).unwrap();

        // Even naming the default explicitly is a choice the fallback must not second-guess.
        for named in [DEFAULT, "elsewhere"] {
            let mut d = ActionsDir::from(named.to_string());
            assert_eq!(d.resolve_legacy(dir.path()), None);
            assert_eq!(d.as_str(), named);
        }
    }

    #[test]
    fn parses_explicit_and_defaults_when_absent() {
        #[derive(Deserialize)]
        struct T {
            #[serde(default)]
            actions_dir: ActionsDir,
        }
        let t: T = toml::from_str("actions_dir = \"lib\"").unwrap();
        assert_eq!(t.actions_dir, ActionsDir::from("lib".to_string()));
        let t: T = toml::from_str("").unwrap();
        assert_eq!(t.actions_dir, ActionsDir::default());
    }
}
