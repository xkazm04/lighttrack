//! Outcome policies through the wired router (track residue, R2): a policy is versioned and never
//! edited, only a manage key of the project may write one or derive under it, and a calibration
//! names a label source the server can resolve.

use axum::http::StatusCode;
use serde_json::{json, Value};

use lighttrack_core::Scope;

use crate::redact::Redactor;
use crate::tests_access_probe::{code, scoped_key};
use crate::tests_ingest::{make_key, setup};
use crate::tests_lab_fixture::{call, ADMIN};

fn verdict_rule(settle_secs: u64) -> Value {
    json!({ "signals": { "accepted": "pass", "rejected": "fail", "viewed": "ignore" },
            "settle_secs": settle_secs })
}

fn policy_uri(project: &str, name: &str) -> String {
    format!("/v1/projects/{project}/outcome-policies/{name}")
}

#[tokio::test]
async fn a_policy_is_versioned_and_an_identical_put_is_a_replay() {
    let (state, store) = setup(Redactor::off());
    let key = make_key(&store, "p-pol");
    let app = crate::build_router(state);
    let uri = policy_uri("p-pol", "thumbs");

    let (st, v1) = call(&app, "PUT", &uri, ADMIN, Some(verdict_rule(60))).await;
    assert_eq!(st, StatusCode::OK, "{v1}");
    assert_eq!((&v1["name"], &v1["version"]), (&json!("thumbs"), &json!(1)));
    assert_eq!(v1["rule"]["schema"], "lighttrack-outcome-policy/1");
    let (_, again) = call(&app, "PUT", &uri, ADMIN, Some(verdict_rule(60))).await;
    assert_eq!(
        again, v1,
        "the same rule is the same version, timestamp included"
    );
    let (_, v2) = call(&app, "PUT", &uri, ADMIN, Some(verdict_rule(120))).await;
    assert_eq!(v2["version"], 2, "a changed rule is a new version: {v2}");

    let list = "/v1/projects/p-pol/outcome-policies";
    let (st, page) = call(&app, "GET", list, &key, None).await;
    assert_eq!(st, StatusCode::OK, "{page}");
    let versions: Vec<u64> = page["policies"]
        .as_array()
        .expect("policies")
        .iter()
        .filter_map(|p| p["version"].as_u64())
        .collect();
    assert_eq!(
        versions,
        vec![2, 1],
        "newest first; v1 is still there, unedited"
    );
    assert_eq!(page["policies"][1]["rule"]["settle_secs"], 60);

    // A rule that cannot be stored, and a name that cannot be a labeler, are named 400s.
    let no_comparator = json!({ "signals": { "labels_applied": "reference" } });
    let (st, e) = call(&app, "PUT", &uri, ADMIN, Some(no_comparator)).await;
    assert_eq!(
        (st, code(&e)),
        (StatusCode::BAD_REQUEST, "bad_request"),
        "{e}"
    );
    let bad_name = policy_uri("p-pol", "Has:Colon");
    let (st, e) = call(&app, "PUT", &bad_name, ADMIN, Some(verdict_rule(0))).await;
    assert_eq!(
        (st, code(&e)),
        (StatusCode::BAD_REQUEST, "bad_request"),
        "{e}"
    );
}

/// What a signal means is ground truth: the app's key cannot write it, an operate key cannot, and
/// a manage key cannot write another project's.
#[tokio::test]
async fn only_a_manage_key_of_the_project_may_write_or_derive() {
    let (state, store) = setup(Redactor::off());
    let app_key = make_key(&store, "p-app");
    let manage = scoped_key(&store, "p-own", vec![Scope::Read, Scope::Manage]);
    let operate = scoped_key(&store, "p-agent", vec![Scope::Read, Scope::Operate]);
    let app = crate::build_router(state);

    let (st, e) = call(
        &app,
        "PUT",
        &policy_uri("p-app", "x"),
        &app_key,
        Some(verdict_rule(0)),
    )
    .await;
    assert_eq!((st, code(&e)), (StatusCode::FORBIDDEN, "forbidden"), "{e}");
    let (st, e) = call(
        &app,
        "PUT",
        &policy_uri("p-agent", "x"),
        &operate,
        Some(verdict_rule(0)),
    )
    .await;
    assert_eq!(
        (st, code(&e)),
        (StatusCode::FORBIDDEN, "ground_truth"),
        "{e}"
    );
    let derive = format!("{}/derive", policy_uri("p-agent", "x"));
    let (st, e) = call(&app, "POST", &derive, &operate, None).await;
    assert_eq!(
        (st, code(&e)),
        (StatusCode::FORBIDDEN, "ground_truth"),
        "{e}"
    );

    let (st, e) = call(
        &app,
        "PUT",
        &policy_uri("p-app", "x"),
        &manage,
        Some(verdict_rule(0)),
    )
    .await;
    assert_eq!(
        (st, code(&e)),
        (StatusCode::FORBIDDEN, "forbidden"),
        "another project's: {e}"
    );
    let (st, v) = call(
        &app,
        "PUT",
        &policy_uri("p-own", "x"),
        &manage,
        Some(verdict_rule(0)),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let (st, d) = call(
        &app,
        "POST",
        &format!("{}/derive", policy_uri("p-own", "x")),
        &manage,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{d}");
    assert_eq!((&d["version"], &d["written"]), (&json!(1), &json!(0)));
    let (st, e) = call(
        &app,
        "POST",
        &format!("{}/derive", policy_uri("p-own", "nope")),
        &manage,
        None,
    )
    .await;
    assert_eq!((st, code(&e)), (StatusCode::NOT_FOUND, "not_found"), "{e}");
}

#[tokio::test]
async fn compute_refuses_a_label_source_it_cannot_resolve() {
    let (state, store) = setup(Redactor::off());
    make_key(&store, "p-src");
    let app = crate::build_router(state);
    let body = |source: &str| {
        Some(json!({ "project_id": "p-src", "judge": "opus", "label_source": source }))
    };
    let uri = "/v1/calibrations/compute";
    let (st, e) = call(&app, "POST", uri, ADMIN, body("people")).await;
    assert_eq!(
        (st, code(&e)),
        (StatusCode::BAD_REQUEST, "bad_request"),
        "{e}"
    );
    let (st, e) = call(&app, "POST", uri, ADMIN, body("outcome:never-written")).await;
    assert_eq!((st, code(&e)), (StatusCode::NOT_FOUND, "not_found"), "{e}");
    // A posted record cannot claim to be outcome-sourced: the server never saw its pairs.
    let claimed = json!({ "project_id": "p-src", "judge": "opus", "kappa": 0.9, "pearson": 0.9,
                          "mae": 0.1, "rmse": 0.1, "n": 40, "kappa_bar": 0.6, "trusted": false,
                          "label_source": "outcome:x@v1", "human_pass": 20, "judge_pass": 20 });
    let (st, rec) = call(&app, "POST", "/v1/calibrations", ADMIN, Some(claimed)).await;
    assert_eq!(st, StatusCode::OK, "{rec}");
    assert!(rec.get("label_source").is_none_or(Value::is_null), "{rec}");
}
