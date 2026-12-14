//! A case's literal `env`, added to its `exec` checks (track residue, M32).
//!
//! An `exec` dimension's `image`, `cmd` and `write` are the rubric's, so every case runs the same
//! command. A task-shaped case says which task it is through a literal `NAME: value` map; this is
//! where that map joins the dimension's own `check.env`, so one `cmd` can dispatch on it.
//!
//! Done as a rubric *value* rather than a new parameter down the judge path: the sandbox job
//! already carries a literal map ([`super::SandboxJob::env`]), both runners already pass it, and
//! [`super::run_exec`] already refuses a credential-shaped name in it. A case's names therefore
//! meet the same last rung a rubric author's do, whatever checked them earlier.

use std::borrow::Cow;
use std::collections::BTreeMap;

use lighttrack_core::Rubric;

use crate::{EngineError, Result};

/// `rubric` as this case must be scored: every `exec` dimension's `check.env` with the case's
/// `env` laid over it. The case wins a clash — it is the more specific statement.
///
/// Borrowed (no copy) when there is nothing to add: no case env, or no `exec` dimension to carry
/// it. `Err` when a name is not a variable name or is credential-shaped; that is an authoring
/// mistake, and it must not reach a runner as a half-merged environment.
pub fn rubric_with_case_env<'a>(
    rubric: &'a Rubric,
    env: Option<&BTreeMap<String, String>>,
) -> Result<Cow<'a, Rubric>> {
    let Some(env) = env.filter(|e| !e.is_empty()) else {
        return Ok(Cow::Borrowed(rubric));
    };
    lighttrack_core::case_env::validate_case_env(env).map_err(EngineError::Other)?;
    if !rubric.dimensions.iter().any(|d| d.kind.is_exec()) {
        return Ok(Cow::Borrowed(rubric));
    }
    let mut merged = rubric.clone();
    for d in merged.dimensions.iter_mut().filter(|d| d.kind.is_exec()) {
        for (k, v) in env {
            d.check.env.insert(k.clone(), v.clone());
        }
    }
    Ok(Cow::Owned(merged))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn rubric() -> Rubric {
        serde_json::from_value(json!({
            "id": "r", "project_id": "p", "name": "tasks", "threshold": 1.0,
            "dimensions": [
                { "key": "works", "description": "the check passes", "kind": "exec",
                  "check": { "image": "lt-fixture:v1", "write": "/work/patch.diff",
                             "cmd": "sh /fixture/check.sh",
                             "env": { "SUITE": "unit", "TASK": "rubric-default" } } },
                { "key": "mentions", "description": "says ok", "kind": "contains",
                  "check": { "expect": "ok" } },
            ],
        }))
        .expect("rubric")
    }

    fn env(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn the_case_env_joins_the_exec_check_and_wins_a_clash() {
        let r = rubric();
        let case = env(&[("TASK", "slugify"), ("EXTRA", "1")]);
        let merged = rubric_with_case_env(&r, Some(&case)).expect("merge");
        let got = &merged.dimensions[0].check.env;
        assert_eq!(got.get("TASK").map(String::as_str), Some("slugify"));
        assert_eq!(got.get("SUITE").map(String::as_str), Some("unit"));
        assert_eq!(got.get("EXTRA").map(String::as_str), Some("1"));
        // Only `exec` dimensions carry an environment.
        assert!(merged.dimensions[1].check.env.is_empty());
        // The rubric itself is untouched: the next case starts from the authored values.
        assert_eq!(
            r.dimensions[0].check.env.get("TASK").map(String::as_str),
            Some("rubric-default")
        );
    }

    #[test]
    fn nothing_to_add_borrows_the_rubric() {
        let r = rubric();
        assert!(matches!(
            rubric_with_case_env(&r, None).unwrap(),
            Cow::Borrowed(_)
        ));
        assert!(matches!(
            rubric_with_case_env(&r, Some(&BTreeMap::new())).unwrap(),
            Cow::Borrowed(_)
        ));
        let mut text_only = rubric();
        text_only.dimensions.remove(0);
        assert!(matches!(
            rubric_with_case_env(&text_only, Some(&env(&[("TASK", "x")]))).unwrap(),
            Cow::Borrowed(_)
        ));
    }

    #[test]
    fn a_credential_shaped_case_name_is_refused_even_with_no_exec_dimension() {
        let mut text_only = rubric();
        text_only.dimensions.remove(0);
        for r in [rubric(), text_only] {
            let e = rubric_with_case_env(&r, Some(&env(&[("GITHUB_TOKEN", "x")])))
                .expect_err("a token never reaches a sandbox")
                .to_string();
            assert!(
                e.contains("GITHUB_TOKEN") && e.contains("credential"),
                "{e}"
            );
        }
    }

    /// The merged value is what the runner is handed: end to end through `run_exec`.
    #[test]
    fn the_merged_env_is_what_the_runner_receives() {
        use std::process::Output;
        use std::sync::Mutex;

        #[derive(Debug, Default)]
        struct Seen(Mutex<Option<BTreeMap<String, String>>>);
        impl crate::SandboxRunner for Seen {
            fn run(&self, job: &crate::SandboxJob<'_>) -> std::io::Result<Output> {
                *self.0.lock().expect("lock") = Some(job.env.clone());
                Err(std::io::Error::other("not run"))
            }
            fn preflight(&self) -> Result<()> {
                Ok(())
            }
            fn determinism(&self, _: &str) -> crate::Determinism {
                crate::Determinism::BestEffort
            }
            fn name(&self) -> &'static str {
                "seen"
            }
        }

        let r = rubric();
        let merged = rubric_with_case_env(&r, Some(&env(&[("TASK", "slugify")]))).unwrap();
        let seen = Seen::default();
        let d = &merged.dimensions[0];
        crate::run_exec(&seen, &d.key, &d.check, "patch").expect("an outcome, not an error");
        let got = seen
            .0
            .lock()
            .unwrap()
            .clone()
            .expect("the runner was called");
        assert_eq!(got.get("TASK").map(String::as_str), Some("slugify"));
        assert_eq!(got.get("SUITE").map(String::as_str), Some("unit"));
    }
}
