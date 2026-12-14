//! Which outcome policy a replay is scored under.
//!
//! Only a policy with a **reference** signal can score a replay: a reference is the right answer
//! as the world recorded it, and both arms can be held against it. A policy that only maps
//! signals to pass or fail describes what happened to the served answer and says nothing about a
//! different one, so it is refused by name rather than half-applied.

use anyhow::{bail, Context, Result};
use serde::Deserialize;

use lighttrack_core::{labeler_for, OutcomePolicy};

use crate::cli::Cli;
use crate::dataset_import::enc;
use crate::http::get;

#[derive(Deserialize)]
struct PolicyList {
    #[serde(default)]
    policies: Vec<OutcomePolicy>,
}

/// `<name>@v<n>`, as the report's `policy` names it.
pub(crate) fn policy_label(p: &OutcomePolicy) -> String {
    format!("{}@v{}", p.name, p.version)
}

/// Who an outcome-scored verdict is recorded as scored by: the labeler the derive door writes for
/// the same policy version, so the two can be told to be the same rule.
pub(crate) fn scored_by(p: &OutcomePolicy) -> String {
    labeler_for(&p.name, p.version)
}

/// The newest version of each policy name.
fn newest(policies: Vec<OutcomePolicy>) -> Vec<OutcomePolicy> {
    let mut out: Vec<OutcomePolicy> = Vec::new();
    for p in policies {
        match out.iter_mut().find(|q| q.name == p.name) {
            Some(q) if q.version < p.version => *q = p,
            Some(_) => {}
            None => out.push(p),
        }
    }
    out
}

/// Pick the reference policy from the project's newest versions. A named policy must exist and
/// carry a reference; unnamed, the project's single reference policy is taken and anything else
/// (none, or several) is `None` with the reason — a replay may still be judge-scored.
fn choose(
    project: &str,
    policies: Vec<OutcomePolicy>,
    named: Option<&str>,
) -> Result<std::result::Result<OutcomePolicy, String>> {
    let policies = newest(policies);
    if let Some(name) = named {
        let Some(p) = policies.into_iter().find(|p| p.name == name) else {
            bail!("--policy: no outcome policy '{name}' in project '{project}'");
        };
        if !p.rule.has_reference() {
            bail!(
                "--policy {} has no reference signal: its outcomes are about the answer that was \
                 served and cannot score a different one — score the replay with --score-by judge",
                policy_label(&p)
            );
        }
        return Ok(Ok(p));
    }
    let mut with_reference: Vec<OutcomePolicy> = policies
        .into_iter()
        .filter(|p| p.rule.has_reference())
        .collect();
    Ok(match with_reference.len() {
        0 => Err("the project has no outcome policy with a reference signal".to_string()),
        1 => Ok(with_reference.remove(0)),
        _ => {
            let names: Vec<&str> = with_reference.iter().map(|p| p.name.as_str()).collect();
            Err(format!(
                "several outcome policies carry a reference ({}): name one with --policy",
                names.join(", ")
            ))
        }
    })
}

/// The policy an outcome-scored replay would run under, or `None` when none applies. Only a
/// `--policy` that cannot be honoured is an error; an unreadable or absent policy list just means
/// this scorer is not available.
pub(crate) fn resolve_policy(
    cli: &Cli,
    http: &reqwest::blocking::Client,
    project: &str,
    named: Option<&str>,
) -> Result<Option<OutcomePolicy>> {
    let path = format!("/v1/projects/{}/outcome-policies", enc(project));
    let list = match get::<PolicyList>(cli, http, &path) {
        Ok(l) => l,
        Err(e) if named.is_some() => {
            return Err(e).context("reading the project's outcome policies")
        }
        Err(e) => {
            eprintln!("  note: outcome policies could not be read ({e:#}); scoring by judge only");
            return Ok(None);
        }
    };
    Ok(match choose(project, list.policies, named)? {
        Ok(p) => Some(p),
        // Not an error: the judge may still score this replay, and `plan` names what is missing
        // when nothing can.
        Err(why) => {
            eprintln!("  note: not scoring by outcome — {why}");
            None
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn policy(name: &str, version: u32, reference: bool) -> OutcomePolicy {
        let signals = if reference {
            json!({ "labels_applied": "reference" })
        } else {
            json!({ "thumb_up": "pass", "thumb_down": "fail" })
        };
        let mut rule = json!({ "schema": "lighttrack-outcome-policy/1", "signals": signals });
        if reference {
            rule["reference"] =
                json!([{ "answer_ptr": "/kind", "ref_ptr": "/kind", "op": "normalized_equal" }]);
        }
        serde_json::from_value(json!({
            "project_id": "p1", "name": name, "version": version, "rule": rule,
        }))
        .expect("a policy")
    }

    #[test]
    fn the_single_reference_policy_is_taken_at_its_newest_version() {
        let list = vec![
            policy("github-labels", 1, true),
            policy("thumbs", 1, false),
            policy("github-labels", 2, true),
        ];
        let p = choose("p1", list, None)
            .unwrap()
            .expect("one reference policy");
        assert_eq!(policy_label(&p), "github-labels@v2");
        assert_eq!(scored_by(&p), "outcome:github-labels@v2");
    }

    #[test]
    fn none_or_several_is_no_policy_with_the_reason() {
        let none = choose("p1", vec![policy("thumbs", 1, false)], None).unwrap();
        assert!(none
            .unwrap_err()
            .contains("no outcome policy with a reference"));
        let two = vec![policy("a", 1, true), policy("b", 1, true)];
        let why = choose("p1", two.clone(), None).unwrap().unwrap_err();
        assert!(why.contains("a, b") && why.contains("--policy"), "{why}");
        // Named, the ambiguity is gone.
        assert_eq!(choose("p1", two, Some("b")).unwrap().unwrap().name, "b");
    }

    /// A named policy that cannot score a candidate is an error, not a silent fall-through to the
    /// judge: the operator asked for it.
    #[test]
    fn a_named_policy_must_exist_and_carry_a_reference() {
        let list = vec![policy("thumbs", 3, false)];
        let err = choose("p1", list.clone(), Some("nope"))
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("no outcome policy 'nope' in project 'p1'"),
            "{err}"
        );
        let err = choose("p1", list, Some("thumbs")).unwrap_err().to_string();
        assert!(err.contains("thumbs@v3 has no reference signal"), "{err}");
    }
}
