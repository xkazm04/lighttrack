//! `lt outcomes` (track residue, M32) — report and read what happened to served answers.
//!
//! `add` is the operator's and the shell script's door to the same ledger the SDKs' `outcome()`
//! writes; it stamps `source: cli` so a row's provenance says a person or a script put it there.

use std::fs;

use anyhow::{Context, Result};
use reqwest::Method;
use serde_json::{json, Value};

use crate::cli::{Cli, OutcomePolicyCmd, OutcomesCmd};
use crate::http::call;
use crate::query::encode as urlencode;

pub(crate) fn run(cli: &Cli, action: &OutcomesCmd) -> Result<()> {
    match action {
        OutcomesCmd::Add {
            subject,
            signal,
            value,
            actor,
            observed_at,
            project,
            source,
            id,
        } => {
            let mut body = json!({ "subject": subject, "signal": signal, "source": source });
            let optional = [
                ("value", value.as_deref().map(parse_value)),
                ("actor", actor.as_deref().map(|s| json!(s))),
                ("observed_at", observed_at.as_deref().map(|s| json!(s))),
                ("project_id", project.as_deref().map(|s| json!(s))),
                ("id", id.as_deref().map(|s| json!(s))),
            ];
            for (key, v) in optional {
                if let Some(v) = v {
                    body[key] = v;
                }
            }
            call(
                cli,
                Method::POST,
                "/v1/outcomes",
                Some(body),
                "list_outcomes",
            )
        }
        OutcomesCmd::List {
            project,
            subject,
            signal,
            since,
            until,
            limit,
            cursor,
        } => {
            let mut path = format!("/v1/outcomes?limit={limit}");
            let filters = [
                ("project", project),
                ("subject", subject),
                ("signal", signal),
                ("since", since),
                ("until", until),
                ("cursor", cursor),
            ];
            for (key, v) in filters {
                if let Some(v) = v {
                    path.push_str(&format!("&{key}={}", urlencode(v)));
                }
            }
            call(cli, Method::GET, &path, None, "list_outcomes")
        }
        OutcomesCmd::Status {
            project,
            policy,
            version,
        } => call(
            cli,
            Method::GET,
            &status_path(project.as_deref(), policy.as_deref(), *version),
            None,
            "get_outcome_coverage",
        ),
        OutcomesCmd::Derive {
            policy,
            project,
            version,
            dry_run,
        } => {
            let mut body = json!({});
            if let Some(v) = version {
                body["version"] = json!(v);
            }
            if *dry_run {
                body["dry_run"] = json!(true);
            }
            let path = format!("{}/derive", policy_path(project, Some(policy)));
            call(
                cli,
                Method::POST,
                &path,
                Some(body),
                "derive_outcome_labels",
            )
        }
        OutcomesCmd::Policy { action } => run_policy(cli, action),
    }
}

fn run_policy(cli: &Cli, action: &OutcomePolicyCmd) -> Result<()> {
    match action {
        OutcomePolicyCmd::Set {
            name,
            project,
            file,
        } => {
            let text = fs::read_to_string(file).with_context(|| format!("reading {file}"))?;
            let rule: Value =
                serde_json::from_str(&text).with_context(|| format!("{file}: invalid JSON"))?;
            let path = policy_path(project, Some(name));
            call(cli, Method::PUT, &path, Some(rule), "put_outcome_policy")
        }
        OutcomePolicyCmd::List { project } => call(
            cli,
            Method::GET,
            &policy_path(project, None),
            None,
            "list_outcome_policies",
        ),
    }
}

fn policy_path(project: &str, name: Option<&str>) -> String {
    let base = format!("/v1/projects/{}/outcome-policies", urlencode(project));
    match name {
        Some(n) => format!("{base}/{}", urlencode(n)),
        None => base,
    }
}

/// Pure so "an omitted flag sends nothing" is testable.
fn status_path(project: Option<&str>, policy: Option<&str>, version: Option<u32>) -> String {
    let mut params: Vec<String> = Vec::new();
    for (key, v) in [("project", project), ("policy", policy)] {
        if let Some(v) = v {
            params.push(format!("{key}={}", urlencode(v)));
        }
    }
    if let Some(v) = version {
        params.push(format!("version={v}"));
    }
    if params.is_empty() {
        return "/v1/outcomes/coverage".to_string();
    }
    format!("/v1/outcomes/coverage?{}", params.join("&"))
}

/// `--value` as JSON when it parses as JSON, otherwise as the string it is: `0.5`, `true` and
/// `["bug"]` keep their type, and `looks good` does not need shell-quoted quotes to be a string.
fn parse_value(raw: &str) -> Value {
    serde_json::from_str(raw).unwrap_or_else(|_| Value::String(raw.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_value_keeps_its_json_type_and_free_text_stays_a_string() {
        assert_eq!(parse_value("0.5"), json!(0.5));
        assert_eq!(parse_value("true"), json!(true));
        assert_eq!(parse_value(r#"["bug","p1"]"#), json!(["bug", "p1"]));
        assert_eq!(parse_value("looks good"), json!("looks good"));
    }

    #[test]
    fn the_status_and_policy_paths_carry_only_what_was_asked() {
        assert_eq!(status_path(None, None, None), "/v1/outcomes/coverage");
        assert_eq!(
            status_path(Some("triage"), Some("github-labels"), Some(2)),
            "/v1/outcomes/coverage?project=triage&policy=github-labels&version=2"
        );
        assert_eq!(
            policy_path("triage", Some("github-labels")),
            "/v1/projects/triage/outcome-policies/github-labels"
        );
        assert_eq!(
            policy_path("a b", None),
            "/v1/projects/a%20b/outcome-policies"
        );
    }

    #[test]
    fn the_verb_tree_parses_status_derive_and_policy() {
        use crate::cli::Cmd;
        use clap::Parser;
        let parse = |args: &[&str]| {
            let mut argv = vec!["lt", "outcomes"];
            argv.extend_from_slice(args);
            Cli::try_parse_from(argv)
                .map(|c| c.cmd)
                .map_err(|e| e.to_string())
        };
        assert!(matches!(
            parse(&["status", "--project", "triage"]),
            Ok(Cmd::Outcomes {
                action: OutcomesCmd::Status { policy: None, .. }
            })
        ));
        assert!(matches!(
            parse(&[
                "derive",
                "github-labels",
                "--project",
                "triage",
                "--dry-run"
            ]),
            Ok(Cmd::Outcomes {
                action: OutcomesCmd::Derive { dry_run: true, .. }
            })
        ));
        assert!(matches!(
            parse(&[
                "policy",
                "set",
                "github-labels",
                "--project",
                "triage",
                "--file",
                "r.json"
            ]),
            Ok(Cmd::Outcomes {
                action: OutcomesCmd::Policy {
                    action: OutcomePolicyCmd::Set { .. }
                }
            })
        ));
        assert!(matches!(
            parse(&["policy", "list", "--project", "triage"]),
            Ok(Cmd::Outcomes {
                action: OutcomesCmd::Policy {
                    action: OutcomePolicyCmd::List { .. }
                }
            })
        ));
        assert!(
            parse(&["derive", "--project", "triage"]).is_err(),
            "the policy is required"
        );
    }
}
