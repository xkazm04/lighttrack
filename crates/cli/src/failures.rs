//! `lt failures` (M34) — read the failure-mode lists and their counts, edit a draft, freeze one.
//!
//! Proposing a list and tagging traces cost model calls, so they are `lt-runner failures`.

use std::fs;

use anyhow::{Context, Result};
use reqwest::Method;
use serde_json::Value;

use crate::cli::{Cli, FailuresCmd};
use crate::http::call;
use crate::query::encode as urlencode;

const BASE: &str = "/v1/failure-taxonomies";

pub(crate) fn run(cli: &Cli, action: &FailuresCmd) -> Result<()> {
    match action {
        FailuresCmd::List { project, status } => call(
            cli,
            Method::GET,
            &with_params(BASE, &[("project", project), ("status", status)]),
            None,
            "list_failure_taxonomies",
        ),
        FailuresCmd::Show { id } => call(
            cli,
            Method::GET,
            &by_id(id, ""),
            None,
            "get_failure_taxonomy",
        ),
        FailuresCmd::Edit { id, file } => {
            let text = fs::read_to_string(file).with_context(|| format!("reading {file}"))?;
            let body: Value =
                serde_json::from_str(&text).with_context(|| format!("{file}: invalid JSON"))?;
            call(
                cli,
                Method::PUT,
                &by_id(id, ""),
                Some(body),
                "get_failure_taxonomy",
            )
        }
        FailuresCmd::Freeze { id } => call(
            cli,
            Method::POST,
            &by_id(id, "/freeze"),
            None,
            "get_failure_taxonomy",
        ),
        FailuresCmd::Summary {
            project,
            taxonomy,
            bucket,
        } => call(
            cli,
            Method::GET,
            &with_params(
                "/v1/failure-modes/summary",
                &[
                    ("project", project),
                    ("taxonomy", taxonomy),
                    ("bucket", &Some(bucket.clone())),
                ],
            ),
            None,
            "get_failure_modes",
        ),
    }
}

fn by_id(id: &str, tail: &str) -> String {
    format!("{BASE}/{}{tail}", urlencode(id))
}

/// Pure so "an omitted flag sends nothing" is testable.
fn with_params(path: &str, params: &[(&str, &Option<String>)]) -> String {
    let set: Vec<String> = params
        .iter()
        .filter_map(|(k, v)| v.as_ref().map(|v| format!("{k}={}", urlencode(v))))
        .collect();
    if set.is_empty() {
        path.to_string()
    } else {
        format!("{path}?{}", set.join("&"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_omitted_flag_sends_nothing_and_a_value_is_encoded() {
        assert_eq!(with_params(BASE, &[("project", &None)]), BASE);
        assert_eq!(
            with_params(
                BASE,
                &[
                    ("project", &Some("a b".to_string())),
                    ("status", &Some("draft".to_string()))
                ]
            ),
            "/v1/failure-taxonomies?project=a%20b&status=draft"
        );
        assert_eq!(
            by_id("a/b", "/freeze"),
            "/v1/failure-taxonomies/a%2Fb/freeze"
        );
    }
}
