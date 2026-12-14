//! `lt outcomes` (track residue, M32) — report and read what happened to served answers.
//!
//! `add` is the operator's and the shell script's door to the same ledger the SDKs' `outcome()`
//! writes; it stamps `source: cli` so a row's provenance says a person or a script put it there.

use anyhow::Result;
use reqwest::Method;
use serde_json::{json, Value};

use crate::cli::{Cli, OutcomesCmd};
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
    }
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
}
