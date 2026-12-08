//! What a read-only `Bash(<command>)` spec may say.
//!
//! The claude CLI matches `Bash(prog args:*)` as a *prefix* and lets the model append anything, so a
//! wildcard is only as safe as the program is under every possible argument. The check is therefore
//! an **allowlist of exact program shapes**, not a denylist:
//!
//! - the program (and, for `git`, the subcommand) must be an exact whole token from [`PROGRAMS`] —
//!   `lsblk` is not `ls`, `git showx` is not `git show`, and `git -c ... log` (a global option in
//!   the subcommand slot) names no known subcommand;
//! - a **wildcard** (`:*`) is admitted only for programs with no writing or executing flag at all
//!   (`wildcard_safe`); `find`, `rg` and `git log|diff|show` have such flags (`-delete`, `--pre`,
//!   `--output`), so they are admitted only as an **exact command line**, whose literal arguments are
//!   then checked against the per-program flag denylist at token boundaries;
//! - shell metacharacters are refused outright, and so is a `*` anywhere but the trailing `:*`.
//!
//! The allowlist is preferred over a denylist because a new flag on `git` or `rg` cannot widen it;
//! the denylist only polices the literal arguments of programs that are allowed an exact shape.

/// (program tokens, wildcard-safe, flags that write or execute)
struct Program {
    words: &'static [&'static str],
    wildcard_safe: bool,
    denied_flags: &'static [&'static str],
}

const GIT_WRITERS: &[&str] = &["--output", "--ext-diff", "--no-index"];

const PROGRAMS: &[Program] = &[
    Program {
        words: &["git", "log"],
        wildcard_safe: false,
        denied_flags: GIT_WRITERS,
    },
    Program {
        words: &["git", "diff"],
        wildcard_safe: false,
        denied_flags: GIT_WRITERS,
    },
    Program {
        words: &["git", "show"],
        wildcard_safe: false,
        denied_flags: GIT_WRITERS,
    },
    Program {
        words: &["git", "status"],
        wildcard_safe: true,
        denied_flags: &[],
    },
    Program {
        words: &["git", "blame"],
        wildcard_safe: true,
        denied_flags: &[],
    },
    Program {
        words: &["git", "ls-files"],
        wildcard_safe: true,
        denied_flags: &[],
    },
    Program {
        words: &["ls"],
        wildcard_safe: true,
        denied_flags: &[],
    },
    Program {
        words: &["cat"],
        wildcard_safe: true,
        denied_flags: &[],
    },
    Program {
        words: &["head"],
        wildcard_safe: true,
        denied_flags: &[],
    },
    Program {
        words: &["tail"],
        wildcard_safe: true,
        denied_flags: &[],
    },
    Program {
        words: &["wc"],
        wildcard_safe: true,
        denied_flags: &[],
    },
    Program {
        words: &["grep"],
        wildcard_safe: true,
        denied_flags: &[],
    },
    Program {
        words: &["rg"],
        wildcard_safe: false,
        denied_flags: &["--pre", "--hostname-bin", "-z", "--search-zip"],
    },
    Program {
        words: &["find"],
        wildcard_safe: false,
        denied_flags: &[
            "-delete", "-exec", "-execdir", "-ok", "-okdir", "-fprint", "-fprint0", "-fprintf",
            "-fls",
        ],
    },
];

const METACHARACTERS: &[char] = &['&', ';', '|', '>', '<', '$', '`', '\n', '\r', '(', ')'];

/// `inner` is the text between `Bash(` and the closing `)`.
pub(crate) fn is_readonly_bash(inner: &str) -> bool {
    if inner.contains(METACHARACTERS) {
        return false;
    }
    let (cmd, wildcard) = match inner.strip_suffix(":*") {
        Some(c) => (c, true),
        None => (inner, false),
    };
    if cmd.contains('*') {
        return false;
    }
    let tokens: Vec<&str> = cmd.split_whitespace().collect();
    let Some(prog) = PROGRAMS
        .iter()
        .find(|p| tokens.len() >= p.words.len() && tokens[..p.words.len()] == *p.words)
    else {
        return false;
    };
    if wildcard && !prog.wildcard_safe {
        return false;
    }
    tokens[prog.words.len()..]
        .iter()
        .all(|t| !denied(t, prog.denied_flags))
}

/// A token is denied when it is the flag itself or `flag=value`; for long flags also any unambiguous
/// abbreviation git/rg would accept (`--out`), which is why a `--` token is matched by prefix.
fn denied(token: &str, flags: &[&str]) -> bool {
    flags.iter().any(|f| {
        token == *f
            || token.strip_prefix(f).is_some_and(|r| r.starts_with('='))
            || (f.starts_with("--")
                && token.starts_with("--")
                && token.len() > 2
                && f.starts_with(token.split('=').next().unwrap_or(token)))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flags_match_at_token_boundaries_including_abbreviations() {
        assert!(!is_readonly_bash("git log --output=x"));
        assert!(!is_readonly_bash("git log --out=x"));
        assert!(!is_readonly_bash("git diff --ext-diff"));
        assert!(!is_readonly_bash("find . -fprint x"));
        assert!(!is_readonly_bash("rg -z foo"));
        assert!(is_readonly_bash("find . -name -deleted"));
        assert!(is_readonly_bash("git log --oneline"));
    }

    #[test]
    fn a_star_is_only_ever_the_trailing_wildcard() {
        assert!(!is_readonly_bash("ls *"));
        assert!(!is_readonly_bash("git log * --output=x"));
        assert!(is_readonly_bash("ls:*"));
    }
}
