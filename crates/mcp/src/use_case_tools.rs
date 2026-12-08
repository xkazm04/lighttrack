//! Use-case registry tools: the declared inventory of a project's LLM call sites.
//!
//! These are NOT `get_usecases` (a cost rollup over `events.name`): they read and write the
//! registry rows that `events.name` is attributed against. The catalog is generated from
//! `lighttrack-contract`; this module only routes. The writer is classified by the contract's
//! `mutating` flag, so `tools::call` keeps it behind `LIGHTTRACK_MCP_ALLOW_WRITES`.

use serde_json::Value;

use crate::client::{enc_q, Client};
use crate::write::{missing, need, pick};

const UPSERT_BODY: &[&str] = &[
    "key",
    "name",
    "description",
    "kind",
    "status",
    "component",
    "expected_models",
    "owner",
];

/// Route a use-case read tool. `None` when `name` is not one, so the caller falls through.
pub(crate) fn read_dispatch(c: &Client, name: &str, args: &Value) -> Option<Result<Value, String>> {
    let r = match name {
        "list_use_cases" => need(args, "project").and_then(|p| c.get(&base(&p))),
        "get_use_case" => match (need(args, "project"), need(args, "use_case")) {
            (Ok(p), Ok(k)) => c.get(&format!("{}/{k}", base(&p))),
            (Err(e), _) | (_, Err(e)) => Err(e),
        },
        "use_case_benchmarks" => match (need(args, "project"), need(args, "use_case")) {
            (Ok(p), Ok(k)) => c.get(&format!("{}/{k}/benchmarks", base(&p))),
            (Err(e), _) | (_, Err(e)) => Err(e),
        },
        "use_case_coverage" => need(args, "project").and_then(|p| c.get(&coverage_path(&p, args))),
        _ => return None,
    };
    Some(r)
}

/// Route the use-case write tool. `None` when `name` is not it.
pub(crate) fn write_dispatch(
    c: &Client,
    name: &str,
    args: &Value,
) -> Option<Result<Value, String>> {
    if name != "upsert_use_case" {
        return None;
    }
    let r = match (need(args, "project"), missing(args, &["key", "name"])) {
        (Err(e), _) | (_, Some(e)) => Err(e),
        (Ok(p), None) => c.post(&base(&p), &pick(args, UPSERT_BODY)),
    };
    Some(r)
}

fn base(project: &str) -> String {
    format!("/v1/projects/{project}/use-cases")
}

fn coverage_path(project: &str, args: &Value) -> String {
    let mut params = Vec::new();
    if let Some(s) = args
        .get("since")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    {
        params.push(format!("since={}", enc_q(s)));
    }
    if let Some(d) = args.get("max_age_days").and_then(Value::as_i64) {
        params.push(format!("max_age_days={d}"));
    }
    let mut p = format!("{}/coverage", base(project));
    if !params.is_empty() {
        p.push('?');
        p.push_str(&params.join("&"));
    }
    p
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::client::enc_seg;

    #[test]
    fn paths_follow_the_registry_routes_with_segments_encoded() {
        assert_eq!(base("p1"), "/v1/projects/p1/use-cases");
        let a = json!({ "since": "2026-01-01T00:00:00Z" });
        assert!(coverage_path("p1", &a).starts_with("/v1/projects/p1/use-cases/coverage?since="));
        assert_eq!(
            coverage_path("p1", &json!({})),
            "/v1/projects/p1/use-cases/coverage"
        );
        assert_eq!(
            coverage_path("p1", &json!({ "max_age_days": 7 })),
            "/v1/projects/p1/use-cases/coverage?max_age_days=7"
        );
        assert_eq!(need(&json!({ "k": "a/b" }), "k").unwrap(), enc_seg("a/b"));
    }

    #[test]
    fn missing_arguments_fail_before_any_request() {
        let c = Client::for_test();
        for (n, a) in [
            ("get_use_case", json!({ "project": "p" })),
            ("list_use_cases", json!({})),
            ("use_case_coverage", json!({})),
            ("use_case_benchmarks", json!({ "project": "p" })),
        ] {
            let e = read_dispatch(&c, n, &a).expect("routed").expect_err(n);
            assert!(e.contains("missing required argument"), "{n}: {e}");
        }
        let e = write_dispatch(
            &c,
            "upsert_use_case",
            &json!({ "project": "p", "key": "k" }),
        )
        .expect("routed")
        .expect_err("name is required");
        assert!(e.contains("name"), "{e}");
    }

    #[test]
    fn other_names_fall_through() {
        let c = Client::for_test();
        assert!(read_dispatch(&c, "get_usecases", &json!({})).is_none());
        assert!(write_dispatch(&c, "create_project", &json!({})).is_none());
    }
}
