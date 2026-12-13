//! Can this machine judge? Either a `claude` CLI the runner can launch, or a provider API key.
//!
//! The lookup mirrors the runner's `resolve_claude_bin` (native installer, then the npm package's
//! real `claude.exe` on Windows, where the PATH shims cannot be launched with quote-heavy args)
//! rather than depending on the engine crate for twenty lines. Key *names* are reported, never
//! values.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use super::check::Check;

/// The env keys a judge accepts (the runner's `providers_from_env` plus README's list).
pub(crate) const JUDGE_KEYS: [&str; 4] = [
    "ANTHROPIC_API_KEY",
    "OPENAI_API_KEY",
    "GEMINI_API_KEY",
    "GOOGLE_API_KEY",
];

/// Everything the detection reads from the machine, injectable so tests do not depend on it.
pub(crate) struct Machine<'a> {
    pub(crate) var: &'a dyn Fn(&str) -> Option<String>,
    pub(crate) exists: &'a dyn Fn(&Path) -> bool,
    pub(crate) windows: bool,
    /// The current directory's `.env`, which `lt-runner` loads (dotenvy) and `lt` does not.
    pub(crate) dotenv: Option<String>,
}

/// The first `dir/name` on a `PATH`-style list that exists.
pub(crate) fn find_on_path(
    path_var: Option<&str>,
    names: &[&str],
    exists: &dyn Fn(&Path) -> bool,
) -> Option<PathBuf> {
    let path_var = path_var?;
    std::env::split_paths(OsStr::new(path_var))
        .flat_map(|dir| names.iter().map(move |n| dir.join(n)))
        .find(|p| exists(p))
}

pub(crate) fn find_claude(m: &Machine) -> Option<PathBuf> {
    if m.windows {
        let known = [
            (m.var)("USERPROFILE").map(|h| PathBuf::from(h).join(r".local\bin\claude.exe")),
            (m.var)("APPDATA").map(|a| {
                PathBuf::from(a).join(r"npm\node_modules\@anthropic-ai\claude-code\bin\claude.exe")
            }),
        ];
        if let Some(p) = known.into_iter().flatten().find(|p| (m.exists)(p)) {
            return Some(p);
        }
    }
    let names: &[&str] = if m.windows {
        &["claude.exe"]
    } else {
        &["claude"]
    };
    find_on_path((m.var)("PATH").as_deref(), names, m.exists)
}

/// Names of judge keys set in the environment, then those only in `./.env` (marked as such: the
/// runner sees them when launched from this directory, a different shell may not).
pub(crate) fn key_names(m: &Machine) -> Vec<String> {
    let mut out: Vec<String> = JUDGE_KEYS
        .iter()
        .filter(|k| (m.var)(k).is_some_and(|v| !v.trim().is_empty()))
        .map(|k| k.to_string())
        .collect();
    if let Some(text) = &m.dotenv {
        for k in JUDGE_KEYS {
            if !out.iter().any(|o| o == k) && dotenv_sets(text, k) {
                out.push(format!("{k} (in ./.env)"));
            }
        }
    }
    out
}

/// Does a `.env` body assign `key` a non-empty value? Tolerates `export ` and quotes.
fn dotenv_sets(text: &str, key: &str) -> bool {
    text.lines().any(|line| {
        let line = line.trim();
        let line = line.strip_prefix("export ").unwrap_or(line);
        match line.split_once('=') {
            Some((k, v)) => k.trim() == key && !v.trim().trim_matches(['"', '\'']).is_empty(),
            None => false,
        }
    })
}

/// A missing credential is a warning, not a failure: tracking and the recorded `lt demo` work
/// without one; only live judging needs it.
pub(crate) fn judge_check(m: &Machine) -> Check {
    let claude = find_claude(m);
    let keys = key_names(m);
    let mut found = Vec::new();
    if let Some(p) = &claude {
        found.push(format!(
            "claude CLI at {} (its login is not checked)",
            p.display()
        ));
    }
    if !keys.is_empty() {
        found.push(format!("keys: {}", keys.join(", ")));
    }
    if found.is_empty() {
        return Check::warn(
            "judge",
            "no judge credential: no claude CLI found and none of ANTHROPIC_API_KEY, \
             OPENAI_API_KEY, GEMINI_API_KEY, GOOGLE_API_KEY is set",
            "install and log in to Claude Code (`npm i -g @anthropic-ai/claude-code`, then \
             `claude`), or set one of those keys (in .env beside where you run lt-runner) and \
             pass `--model <provider>/<model>` to the runner",
        );
    }
    Check::ok("judge", found.join("; "))
}

#[cfg(test)]
mod tests {
    use std::collections::{HashMap, HashSet};

    use super::*;

    fn run<T>(
        vars: &[(&str, &str)],
        files: &[PathBuf],
        windows: bool,
        dotenv: Option<&str>,
        f: impl Fn(&Machine) -> T,
    ) -> T {
        let vars: HashMap<String, String> = vars
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        let files: HashSet<PathBuf> = files.iter().cloned().collect();
        let var = |k: &str| vars.get(k).cloned();
        let exists = |p: &Path| files.contains(p);
        f(&Machine {
            var: &var,
            exists: &exists,
            windows,
            dotenv: dotenv.map(str::to_string),
        })
    }

    fn path_of(dirs: &[&str]) -> String {
        std::env::join_paths(dirs)
            .expect("join")
            .to_string_lossy()
            .into_owned()
    }

    #[test]
    fn the_npm_claude_exe_is_found_on_windows_without_it_being_on_path() {
        let exe = PathBuf::from(r"C:\U\AppData\Roaming")
            .join(r"npm\node_modules\@anthropic-ai\claude-code\bin\claude.exe");
        let vars = [("APPDATA", r"C:\U\AppData\Roaming")];
        let got = run(&vars, std::slice::from_ref(&exe), true, None, find_claude);
        assert_eq!(got, Some(exe));
    }

    #[test]
    fn claude_on_path_is_found_and_nothing_is_invented_when_absent() {
        let dir = std::env::temp_dir().join("lt-doctor-bin");
        let bin = dir.join("claude");
        let path = path_of(&[dir.to_str().expect("utf8")]);
        let vars = [("PATH", path.as_str())];
        assert_eq!(
            run(&vars, std::slice::from_ref(&bin), false, None, find_claude),
            Some(bin)
        );
        assert_eq!(run(&vars, &[], false, None, find_claude), None);
    }

    #[test]
    fn key_names_come_from_env_and_dotenv_but_never_carry_values() {
        let vars = [("OPENAI_API_KEY", "sk-secret"), ("GEMINI_API_KEY", "  ")];
        let dotenv = "export ANTHROPIC_API_KEY=\"sk-ant\"\nGOOGLE_API_KEY=\n";
        let names = run(&vars, &[], false, Some(dotenv), key_names);
        assert_eq!(
            names,
            vec!["OPENAI_API_KEY", "ANTHROPIC_API_KEY (in ./.env)"]
        );
        assert!(!names.join(" ").contains("sk-"));
    }

    #[test]
    fn no_credential_is_a_warning_with_a_fix_and_any_one_is_ok() {
        use crate::doctor::check::Status;
        let none = run(&[], &[], false, None, judge_check);
        assert_eq!(none.status, Status::Warn);
        assert!(none.fix.is_some());
        let keyed = run(&[("GEMINI_API_KEY", "x")], &[], false, None, judge_check);
        assert_eq!(keyed.status, Status::Ok);
        assert!(keyed.detail.contains("GEMINI_API_KEY") && !keyed.detail.contains("=x"));
    }
}
