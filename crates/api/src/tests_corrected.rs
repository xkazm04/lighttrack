//! `GET /v1/benchmarks/{id}/corrected` over the recorded issue-triage run.

use axum::http::StatusCode;
use serde_json::{json, Value};

use crate::redact::Redactor;
use crate::tests_ingest::{make_key, setup};
use crate::tests_lab::{admin, call, label, label_all, seed, Lab, PROJECT};

fn row<'a>(v: &'a Value, target: &str) -> &'a Value {
    v["targets"]
        .as_array()
        .expect("targets")
        .iter()
        .find(|r| r["target"] == target)
        .unwrap_or_else(|| panic!("no row for {target}: {v}"))
}

fn near(v: &Value, want: f64) -> bool {
    v.as_f64().is_some_and(|x| (x - want).abs() < 5e-4)
}

fn uri(lab: &Lab, query: &str) -> String {
    format!("/v1/benchmarks/{}/corrected{query}", lab.benchmark_id)
}

/// Every cell labelled: four rows, each the human rate with no width.
#[tokio::test]
async fn full_labels_restate_every_target_exactly() {
    let (state, store) = setup(Redactor::off());
    let lab = seed(&store, "claude-fable-5-2");
    let app = crate::build_router(state);
    label_all(&store, &lab);
    let (st, v) = admin(&app, "GET", &uri(&lab, ""), None).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["matrix_id"], lab.matrix_id);
    assert_eq!(v["targets"].as_array().expect("targets").len(), 4);
    for (target, judged, human) in [
        ("claude/haiku@low", 0.750, 0.583),
        ("claude/sonnet@low", 0.833, 0.667),
        ("claude/opus@low", 0.889, 0.806),
        ("codex/gpt-5.6-sol@low", 0.806, 0.722),
    ] {
        let r = row(&v, target);
        assert_eq!(r["status"], "ok", "{r}");
        assert_eq!(
            (r["n_cells"].as_u64(), r["n_labels"].as_u64()),
            (Some(36), Some(36))
        );
        assert!(near(&r["judged_rate"], judged), "{r}");
        assert!(near(&r["corrected_rate"], human), "{r}");
        assert_eq!(r["lo"], r["hi"], "no width: {r}");
        assert!(r.get("more_labels_for").is_none(), "{r}");
    }
    assert!(v.get("baseline").is_none(), "no baseline asked: {v}");
}

/// The paired test on labels beside the judged delta, baseline opus.
#[tokio::test]
async fn baseline_adds_the_paired_test_on_labels() {
    let (state, store) = setup(Redactor::off());
    let lab = seed(&store, "claude-fable-5-2");
    let app = crate::build_router(state);
    label_all(&store, &lab);
    let (st, v) = admin(&app, "GET", &uri(&lab, "?baseline=claude/opus@low"), None).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let paired = v["baseline"]["paired"].as_array().expect("paired");
    assert_eq!(v["baseline"]["target"], "claude/opus@low");
    assert_eq!(paired.len(), 3, "every target but the baseline");
    for (target, delta, z, judged) in [
        ("claude/sonnet@low", -0.1389, -2.376, -0.0556),
        ("claude/haiku@low", -0.2222, -3.162, -0.1389),
    ] {
        let r = paired.iter().find(|r| r["target"] == target).expect("row");
        assert_eq!(r["source"], "label");
        assert_eq!((&r["n"], &r["status"]), (&json!(36), &json!("ok")));
        assert!(near(&r["mean_delta"], delta), "{r}");
        assert!(r["z"].as_f64().is_some_and(|x| (x - z).abs() < 5e-3), "{r}");
        assert!(near(&r["judged_delta"], judged), "{r}");
    }

    let (st, v) = admin(&app, "GET", &uri(&lab, "?baseline=nobody"), None).await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "{v}");
    assert!(
        v.to_string().contains("claude/opus@low"),
        "names the targets: {v}"
    );
}

/// After a label session, the same read answers per target with what its labels support, and a
/// read key is enough to see it.
#[tokio::test]
async fn after_a_session_four_rows_and_a_read_key_reads_them() {
    let (state, store) = setup(Redactor::off());
    let lab = seed(&store, "claude-fable-5-2");
    let app = crate::build_router(state);
    let body = json!({ "project_id": PROJECT, "benchmark_id": lab.benchmark_id,
                       "labeler": "maintainer", "budget": 40 });
    let (st, session) = admin(&app, "POST", "/v1/label-sessions", Some(body)).await;
    assert_eq!(st, StatusCode::OK, "{session}");
    let sid = session["id"].as_str().expect("id");
    for q in session["queue"].as_array().expect("queue") {
        let score_id = q["score_id"].as_str().expect("score_id");
        let pass = lab.human_pass(score_id);
        let label = json!({ "project_id": PROJECT, "subject": format!("score:{score_id}"),
                            "value": if pass { 1.0 } else { 0.0 }, "pass": pass,
                            "labeler": "maintainer", "session_id": sid });
        let (st, v) = admin(&app, "POST", "/v1/labels", Some(label)).await;
        assert_eq!(st, StatusCode::OK, "{v}");
    }

    let other = make_key(&store, "another-project");
    let (st, _) = call(&app, Some(&other), "GET", &uri(&lab, ""), None).await;
    assert_eq!(
        st,
        StatusCode::NOT_FOUND,
        "another project's key does not see it"
    );
    // A project key with the default scopes (ingest, read): no manage, no admin.
    let token = make_key(&store, PROJECT);
    let (st, v) = call(
        &app,
        Some(&token),
        "GET",
        &uri(&lab, "?matrix=latest"),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let rows = v["targets"].as_array().expect("targets");
    assert_eq!(rows.len(), 4);
    let labels: u64 = rows.iter().map(|r| r["n_labels"].as_u64().unwrap()).sum();
    assert_eq!(labels, 40, "every session answer lands on one target's row");
    for r in rows {
        let status = r["status"].as_str().expect("status");
        match status {
            "ok" => {
                let (lo, rate, hi) = (
                    r["lo"].as_f64().unwrap(),
                    r["corrected_rate"].as_f64().unwrap(),
                    r["hi"].as_f64().unwrap(),
                );
                assert!(lo <= rate && rate <= hi && hi - lo > 0.0, "{r}");
            }
            "insufficient_labels" | "stratum_unlabelled" => {
                assert!(
                    r.get("corrected_rate").is_none() && r.get("lo").is_none(),
                    "{r}"
                );
            }
            other => panic!("unknown status {other}"),
        }
    }

    let (st, _) = call(&app, None, "GET", &uri(&lab, ""), None).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);
}

/// Nine labels on one target: the row reports the judged rate and declines to correct it.
#[tokio::test]
async fn too_few_labels_report_without_estimating() {
    let (state, store) = setup(Redactor::off());
    let lab = seed(&store, "claude-fable-5-2");
    let app = crate::build_router(state);
    let ids: Vec<&str> = (1..=9)
        .map(|i| lab.score_of(i, "claude/haiku@low"))
        .collect();
    label(&store, &lab, &ids);
    let (st, v) = admin(&app, "GET", &uri(&lab, ""), None).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let r = row(&v, "claude/haiku@low");
    assert_eq!(r["status"], "insufficient_labels");
    assert_eq!(r["n_labels"], 9);
    assert!(
        near(&r["judged_rate"], 0.75) && r.get("corrected_rate").is_none(),
        "{r}"
    );
    assert_eq!(row(&v, "claude/opus@low")["n_labels"], 0);

    // Three cases labelled for both targets are not a test, however cleanly they split.
    let ids: Vec<&str> = (1..=3)
        .map(|i| lab.score_of(i, "claude/opus@low"))
        .collect();
    label(&store, &lab, &ids);
    let (st, v) = admin(&app, "GET", &uri(&lab, "?baseline=claude/opus@low"), None).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let paired = v["baseline"]["paired"].as_array().expect("paired");
    let r = paired
        .iter()
        .find(|r| r["target"] == "claude/haiku@low")
        .expect("row");
    assert_eq!(
        (&r["n"], &r["status"]),
        (&json!(3), &json!("insufficient_pairs"))
    );
    assert!(
        r.get("z").is_none() && r.get("p").is_none() && r.get("mean_delta").is_none(),
        "{r}"
    );
}
