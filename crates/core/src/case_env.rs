//! A case's literal `env` (track residue, M32): the values one case hands its `exec` check.
//!
//! An `exec` dimension's `image`, `cmd` and `write` belong to the rubric, so every case of a
//! benchmark runs the same command. A task-shaped case still has to say *which* task it is; it does
//! that with a literal `NAME: value` map the command dispatches on. Literal is the whole design: the
//! values come from the case as written, never from this host's environment.
//!
//! The names answer to the same rule a rubric's `check.env` does
//! ([`crate::rubric::credential_shaped_env`]), because they end up in the same place — in front of
//! model-written code.

use std::collections::BTreeMap;

use crate::rubric::credential_shaped_env;

/// Whether `name` can be an environment variable name at all.
pub fn is_env_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .enumerate()
            .all(|(i, b)| b == b'_' || b.is_ascii_alphabetic() || (i > 0 && b.is_ascii_digit()))
}

/// `Err(reason)` when a case's `env` carries a name a sandbox may not be handed.
pub fn validate_case_env(env: &BTreeMap<String, String>) -> Result<(), String> {
    for name in env.keys() {
        if !is_env_name(name) {
            return Err(format!(
                "case `env` name `{name}` is not an environment variable name"
            ));
        }
        if credential_shaped_env(name) {
            return Err(format!(
                "case `env` sets `{name}`, whose name looks like a credential. A sandbox runs \
                 untrusted model-written code and never receives one; a case's env is for fixture \
                 values (which task, which test), under a different name."
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn fixture_names_pass() {
        validate_case_env(&env(&[("TASK", "slugify"), ("_T2", "x")])).expect("fixture values");
    }

    #[test]
    fn a_credential_shaped_name_is_refused_by_name() {
        for name in ["API_KEY", "github_token", "DbPassword", "SESSION_COOKIE"] {
            let e = validate_case_env(&env(&[(name, "x")])).expect_err(name);
            assert!(e.contains(name) && e.contains("credential"), "{e}");
        }
    }

    #[test]
    fn a_name_that_is_not_a_name_is_refused() {
        for name in ["", "1A", "A-B", "A B", "A=B"] {
            assert!(validate_case_env(&env(&[(name, "x")])).is_err(), "`{name}`");
        }
    }
}
