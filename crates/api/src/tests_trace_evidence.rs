//! What a trace verdict was formed over decides what makes it stale (M34).

use axum::http::StatusCode;
use axum::Router;
use serde_json::{json, Value};

use crate::redact::Redactor;
use crate::tests_ingest::{ingest, make_key, setup};
use crate::tests_lab_fixture::{call, ok};

async fn span(app: &Router, key: &str, id: &str, parent: Option<&str>) -> String {
    let mut body = json!({
        "provider": "anthropic", "model": "claude-haiku-4-5", "cost_usd": 0.0,
        "usage": { "input": 1, "output": 1 }, "trace_id": "tr", "span_id": id,
        "input": "question", "output": format!("answer of {id}"),
    });
    if let Some(p) = parent {
        body["parent_span_id"] = json!(p);
    }
    let (st, v) = ingest(app, key, body).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    v["id"].as_str().expect("id").to_string()
}

fn verdict(evidence: Option<&str>, by: &str) -> Value {
    let mut v = json!({ "rubric": "r", "value": 0.9, "scored_by": by });
    if let Some(e) = evidence {
        v["evidence"] = json!(e);
    }
    v
}

async fn stale_reason(app: &Router, key: &str, by: &str) -> Value {
    let (_, d) = call(app, "GET", "/v1/traces/tr", key, None).await;
    let rows = d["scores"].as_array().expect("scores").clone();
    let row = rows.into_iter().find(|s| s["scored_by"] == by);
    row.expect("the verdict")["stale"]["reason"].clone()
}

#[tokio::test]
async fn an_added_span_changes_a_whole_trace_verdict_and_only_grows_a_root_one() {
    let (state, store) = setup(Redactor::off());
    let key = make_key(&store, "p-ev");
    let app = crate::build_router(state);
    span(&app, &key, "s1", None).await;
    let uri = "/v1/traces/tr/score";

    let whole = ok(&app, "POST", uri, &key, verdict(Some("trace"), "whole")).await;
    assert_eq!(whole["detail"]["coverage"]["evidence"], "trace", "{whole}");
    let root = ok(&app, "POST", uri, &key, verdict(None, "root")).await;
    assert!(
        root["detail"]["coverage"].get("evidence").is_none(),
        "root is the default and is left out: {root}"
    );
    for by in ["whole", "root"] {
        assert!(
            stale_reason(&app, &key, by).await.is_null(),
            "{by} was just written and nothing moved"
        );
    }

    let child = span(&app, &key, "s2", Some("s1")).await;
    assert_eq!(stale_reason(&app, &key, "whole").await, "changed");
    assert_eq!(stale_reason(&app, &key, "root").await, "grown");

    // A verdict on one inner call did not read the whole trace, whatever it says.
    let mut one = verdict(Some("trace"), "x");
    one["event_id"] = json!(child);
    let (st, v) = call(&app, "POST", uri, &key, Some(one)).await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "{v}");
    let (st, _) = call(&app, "POST", uri, &key, Some(verdict(Some("some"), "x"))).await;
    assert!(
        st.is_client_error(),
        "an unknown evidence is refused, not defaulted"
    );
}
