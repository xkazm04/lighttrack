//! Judge forge over the recorded issue-triage run: the cut, the trials on the train half, the one
//! look at the sealed half, and the rubric version a better threshold earns.
//!
//! Expected numbers are recomputed here from the fixture and the split rule, never read back from
//! the route under test.

use axum::http::StatusCode;
use axum::Router;
use serde_json::{json, Value};

use lighttrack_core::case_key::case_key;
use lighttrack_core::judge_trial::default_thresholds;
use lighttrack_core::{half_of, kappa_at, ForgePair, SplitHalf};

use crate::redact::Redactor;
use crate::tests_ingest::{make_key, setup};
use crate::tests_lab::{admin, call, label, label_all, seed, Lab, PROJECT};

const JUDGE: &str = "claude-fable-5-2";

/// One half of the recording as the split rule cuts it.
fn half(lab: &Lab, which: SplitHalf) -> Vec<ForgePair> {
    lab.fixture
        .cells
        .iter()
        .enumerate()
        .map(|(i, c)| ForgePair {
            subject: format!("score:{}", lab.score_ids[i]),
            case_key: case_key(&lab.benchmark_id, c.case_index),
            human: f64::from(u8::from(c.human_pass)),
            judge: c.overall,
        })
        .filter(|p| half_of(&lab.rubric_id, &p.case_key) == which)
        .collect()
}

/// κ of the judge read at `line` on one half, by the fixture.
fn kappa(lab: &Lab, which: SplitHalf, line: f64) -> Option<f64> {
    kappa_at(&half(lab, which), lab.fixture.threshold, line).kappa
}

async fn split(app: &Router, lab: &Lab) -> Value {
    let body = json!({ "project_id": PROJECT, "rubric_id": lab.rubric_id, "judge": JUDGE });
    let (st, v) = admin(app, "POST", "/v1/label-splits", Some(body)).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    v
}

async fn trials(app: &Router, split_id: &str, thresholds: Option<Value>) -> Value {
    let mut body = json!({ "project_id": PROJECT, "split_id": split_id });
    if let Some(t) = thresholds {
        body["thresholds"] = t;
    }
    let (st, v) = admin(app, "POST", "/v1/judge-trials", Some(body)).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    v
}

async fn unseal(app: &Router, split_id: &str, trial_id: &str) -> (StatusCode, Value) {
    admin(
        app,
        "POST",
        &format!("/v1/label-splits/{split_id}/unseal"),
        Some(json!({ "project_id": PROJECT, "trial_id": trial_id })),
    )
    .await
}

/// The trial id for one pass line in a `POST /v1/judge-trials` answer.
fn trial_at(v: &Value, line: f64) -> String {
    v["trials"]
        .as_array()
        .expect("trials")
        .iter()
        .find(|t| (t["candidate"]["threshold"].as_f64().unwrap() - line).abs() < 1e-9)
        .unwrap_or_else(|| panic!("no trial at {line}: {v}"))["id"]
        .as_str()
        .unwrap()
        .to_string()
}

async fn no_calibration(app: &Router) {
    let uri = format!("/v1/calibrations?project={PROJECT}");
    let (_, v) = admin(app, "GET", &uri, None).await;
    assert_eq!(
        v["calibrations"],
        json!([]),
        "forge never writes a calibration"
    );
}

fn near(v: &Value, want: Option<f64>) -> bool {
    match (v.as_f64(), want) {
        (Some(a), Some(b)) => (a - b).abs() < 1e-9,
        (None, None) => true,
        _ => false,
    }
}

#[tokio::test]
async fn a_split_cuts_every_pair_by_case_and_says_nothing_of_the_sealed_half() {
    let (state, store) = setup(Redactor::off());
    let lab = seed(&store, JUDGE);
    label_all(&store, &lab);
    let app = crate::build_router(state);

    let v = split(&app, &lab).await;
    let s = &v["split"];
    let (train, sealed) = (half(&lab, SplitHalf::Train), half(&lab, SplitHalf::Sealed));
    assert_eq!(s["train_n"].as_u64(), Some(train.len() as u64));
    assert_eq!(s["sealed_n"].as_u64(), Some(sealed.len() as u64));
    assert_eq!(
        s["train_n"].as_u64().unwrap() + s["sealed_n"].as_u64().unwrap(),
        144
    );
    assert_eq!(
        s["train_cases"].as_u64().unwrap() + s["sealed_cases"].as_u64().unwrap(),
        36
    );
    assert_eq!(
        s["judge"], "anthropic/claude-fable-5-2",
        "the canonical key"
    );
    assert_eq!(v["excluded"], json!({ "no_case": 0, "other_benchmark": 0 }));

    // The train half is described; the sealed half is counted and nothing more.
    let stock = &s["train_stock"];
    assert!(
        near(&stock["kappa"], kappa(&lab, SplitHalf::Train, 0.8)),
        "{stock}"
    );
    assert_eq!(stock["n"], s["train_n"]);
    assert!((stock["threshold"].as_f64().unwrap() - 0.8).abs() < 1e-9);
    for absent in [
        "sealed_result",
        "unsealed_at",
        "unsealed_trial_id",
        "accepted_rubric_id",
    ] {
        assert!(s.get(absent).is_none(), "{absent} before any unseal: {s}");
    }
    let sealed_kappa = kappa(&lab, SplitHalf::Sealed, 0.8).expect("defined on the fixture");
    assert!(
        !v.to_string().contains(&format!("{sealed_kappa}")),
        "the sealed half's agreement must not be in the answer"
    );

    let id = s["id"].as_str().unwrap();
    let (st, got) = admin(&app, "GET", &format!("/v1/label-splits/{id}"), None).await;
    assert_eq!(st, StatusCode::OK, "{got}");
    assert_eq!((&got["split"], &got["trials"]), (s, &json!([])));

    // Tenancy and scope: a read key of this project may read it and may not make one; another
    // project's key does not see it.
    let reader = make_key(&store, PROJECT);
    let uri = format!("/v1/label-splits/{id}");
    assert_eq!(
        call(&app, Some(&reader), "GET", &uri, None).await.0,
        StatusCode::OK
    );
    let body = json!({ "rubric_id": lab.rubric_id, "judge": JUDGE });
    let (st, _) = call(&app, Some(&reader), "POST", "/v1/label-splits", Some(body)).await;
    assert_eq!(st, StatusCode::FORBIDDEN, "splitting needs manage");
    let other = make_key(&store, "another-project");
    assert_eq!(
        call(&app, Some(&other), "GET", &uri, None).await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        call(&app, None, "GET", &uri, None).await.0,
        StatusCode::UNAUTHORIZED
    );
    no_calibration(&app).await;
}

#[tokio::test]
async fn trials_write_one_train_row_per_threshold() {
    let (state, store) = setup(Redactor::off());
    let lab = seed(&store, JUDGE);
    label_all(&store, &lab);
    let app = crate::build_router(state);
    let s = split(&app, &lab).await;
    let id = s["split"]["id"].as_str().unwrap();

    let v = trials(&app, id, None).await;
    let rows = v["trials"].as_array().expect("trials");
    let skipped = v["skipped"].as_array().expect("skipped");
    assert_eq!(
        rows.len() + skipped.len(),
        10,
        "one per default pass line: {v}"
    );
    assert_eq!(v["stock"], s["split"]["train_stock"]);
    for r in rows {
        assert_eq!(
            (&r["half"], &r["kind"]),
            (&json!("train"), &json!("threshold"))
        );
        assert_eq!(r["n"], s["split"]["train_n"]);
        assert_eq!(r["cost_usd"].as_f64(), Some(0.0), "no judge was called");
        let line = r["candidate"]["threshold"].as_f64().unwrap();
        assert!(
            near(&r["kappa"], kappa(&lab, SplitHalf::Train, line)),
            "at {line}: {r}"
        );
    }
    for line in default_thresholds() {
        let line = (line * 10_000.0).round() / 10_000.0;
        let defined = kappa(&lab, SplitHalf::Train, line).is_some();
        let tried = rows
            .iter()
            .any(|r| (r["candidate"]["threshold"].as_f64().unwrap() - line).abs() < 1e-9);
        assert_eq!(tried, defined, "at {line}");
    }
    let kappas: Vec<f64> = rows.iter().map(|r| r["kappa"].as_f64().unwrap()).collect();
    assert!(
        kappas.windows(2).all(|w| w[0] >= w[1]),
        "best first: {kappas:?}"
    );

    // Named lines, each once; and the ledger keeps every row ever tried, oldest first.
    let named = trials(&app, id, Some(json!([0.9, 0.85, 0.9]))).await;
    assert_eq!(named["trials"].as_array().unwrap().len(), 2);
    let uri = format!("/v1/judge-trials?split_id={id}&project={PROJECT}");
    let (st, all) = admin(&app, "GET", &uri, None).await;
    assert_eq!(st, StatusCode::OK, "{all}");
    let all = all["trials"].as_array().unwrap();
    assert_eq!(all.len(), rows.len() + 2);
    assert!(all.iter().all(|t| t["half"] == "train"));

    let bad = json!({ "project_id": PROJECT, "split_id": id, "thresholds": [1.5] });
    let (st, _) = admin(&app, "POST", "/v1/judge-trials", Some(bad)).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    let none = json!({ "project_id": PROJECT, "split_id": "nope" });
    let (st, _) = admin(&app, "POST", "/v1/judge-trials", Some(none)).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    no_calibration(&app).await;
}

#[tokio::test]
async fn the_sealed_half_is_read_once() {
    let (state, store) = setup(Redactor::off());
    let lab = seed(&store, JUDGE);
    label_all(&store, &lab);
    let app = crate::build_router(state);
    let s = split(&app, &lab).await;
    let id = s["split"]["id"].as_str().unwrap();
    let tried = trials(&app, id, Some(json!([0.9, 0.5]))).await;
    let (high, low) = (trial_at(&tried, 0.9), trial_at(&tried, 0.5));

    let (st, _) = unseal(&app, id, "no-such-trial").await;
    assert_eq!(st, StatusCode::NOT_FOUND, "an unknown trial opens nothing");

    let (st, first) = unseal(&app, id, &high).await;
    assert_eq!(st, StatusCode::OK, "{first}");
    let r = &first["result"];
    let (stock, tuned) = (
        kappa(&lab, SplitHalf::Sealed, 0.8),
        kappa(&lab, SplitHalf::Sealed, 0.9),
    );
    assert!(near(&r["stock"]["kappa"], stock), "{r}");
    assert!(near(&r["tuned"]["kappa"], tuned), "{r}");
    assert_eq!(r["stock"]["n"], s["split"]["sealed_n"]);
    assert_eq!(r["trial_id"], json!(high));
    assert_eq!(r["prior_unseals"], 0);
    let better = matches!((tuned, stock), (Some(t), Some(k)) if t > k);
    assert_eq!(r["verdict"], if better { "better" } else { "not_better" });

    // Again with the same trial, and with another: both refused, both shown the stored result.
    for again in [&high, &low] {
        let (st, v) = unseal(&app, id, again).await;
        assert_eq!(st, StatusCode::CONFLICT, "{v}");
        assert_eq!(v["error"]["code"], "conflict");
        assert!(v["error"]["message"]
            .as_str()
            .unwrap()
            .starts_with("already_unsealed"));
        assert_eq!(&v["result"], r, "the stored result, not a new one");
    }

    let (_, got) = admin(&app, "GET", &format!("/v1/label-splits/{id}"), None).await;
    assert_eq!(&got["split"]["sealed_result"], r);
    assert_eq!(got["split"]["unsealed_trial_id"], json!(high));
    let sealed_rows: Vec<&Value> = got["trials"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|t| t["half"] == "sealed")
        .collect();
    assert_eq!(sealed_rows.len(), 1, "the one look is on the ledger");
    assert!(near(&sealed_rows[0]["kappa"], tuned));
    no_calibration(&app).await;
}

#[tokio::test]
async fn twenty_labelled_pairs_are_too_few_to_split() {
    let (state, store) = setup(Redactor::off());
    let lab = seed(&store, JUDGE);
    let ids: Vec<&str> = lab.score_ids.iter().take(20).map(String::as_str).collect();
    label(&store, &lab, &ids);
    let app = crate::build_router(state);

    let body = json!({ "project_id": PROJECT, "rubric_id": lab.rubric_id, "judge": JUDGE });
    let (st, v) = admin(&app, "POST", "/v1/label-splits", Some(body)).await;
    assert_eq!(st, StatusCode::CONFLICT, "{v}");
    let msg = v["error"]["message"].as_str().unwrap();
    assert!(msg.starts_with("insufficient_labels"), "{msg}");
    assert!(
        msg.contains("train:") && msg.contains("sealed:"),
        "the counts: {msg}"
    );

    let unknown = json!({ "project_id": PROJECT, "rubric_id": "nope", "judge": JUDGE });
    let (st, _) = admin(&app, "POST", "/v1/label-splits", Some(unknown)).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
}

/// A pass line that is better on the sealed half and one that is not, by the fixture.
fn a_better_and_a_worse_line(lab: &Lab) -> (f64, f64) {
    let stock = kappa(lab, SplitHalf::Sealed, 0.8).expect("stock");
    let lines: Vec<f64> = default_thresholds()
        .into_iter()
        .map(|l| (l * 10_000.0).round() / 10_000.0)
        .filter(|l| kappa(lab, SplitHalf::Train, *l).is_some())
        .collect();
    let sealed = |l: &f64| kappa(lab, SplitHalf::Sealed, *l);
    let better = lines.iter().find(|l| sealed(l).is_some_and(|k| k > stock));
    let worse = lines.iter().find(|l| !sealed(l).is_some_and(|k| k > stock));
    (
        *better.expect("the recording has a line that helps on the sealed half"),
        *worse.expect("and one that does not"),
    )
}

#[tokio::test]
async fn accept_mints_a_rubric_version_only_for_a_better_result() {
    let (state, store) = setup(Redactor::off());
    let lab = seed(&store, JUDGE);
    label_all(&store, &lab);
    let app = crate::build_router(state);
    let (good, bad) = a_better_and_a_worse_line(&lab);
    let accept = |id: &str| format!("/v1/label-splits/{id}/accept");

    // Not unsealed, then unsealed and not better: nothing to accept either way.
    let first = split(&app, &lab).await;
    let a = first["split"]["id"].as_str().unwrap();
    let (st, v) = admin(&app, "POST", &accept(a), Some(json!({}))).await;
    assert_eq!(st, StatusCode::CONFLICT, "{v}");
    assert!(v["error"]["message"]
        .as_str()
        .unwrap()
        .starts_with("not_unsealed"));
    let tried = trials(&app, a, Some(json!([bad]))).await;
    let (st, r) = unseal(&app, a, &trial_at(&tried, bad)).await;
    assert_eq!(st, StatusCode::OK, "{r}");
    assert_eq!(r["result"]["verdict"], "not_better");
    let (st, v) = admin(&app, "POST", &accept(a), Some(json!({}))).await;
    assert_eq!(st, StatusCode::CONFLICT, "{v}");
    assert!(v["error"]["message"]
        .as_str()
        .unwrap()
        .starts_with("not_better"));

    // A second split of the same rubric and judge has the same sealed cases, and says so.
    let second = split(&app, &lab).await;
    let b = second["split"]["id"].as_str().unwrap();
    assert_eq!(
        second["split"]["pairs_digest"],
        first["split"]["pairs_digest"]
    );
    let tried = trials(&app, b, Some(json!([good]))).await;
    let (st, r) = unseal(&app, b, &trial_at(&tried, good)).await;
    assert_eq!(st, StatusCode::OK, "{r}");
    assert_eq!(r["result"]["verdict"], "better");
    assert_eq!(
        r["result"]["prior_unseals"], 1,
        "these cases were opened once before"
    );

    let project_key = make_key(&store, PROJECT);
    let (st, _) = call(
        &app,
        Some(&project_key),
        "POST",
        &accept(b),
        Some(json!({})),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::FORBIDDEN,
        "a rubric version is admin's to mint"
    );

    let (st, v) = admin(&app, "POST", &accept(b), Some(json!({}))).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let minted = v["rubric"]["id"].as_str().unwrap();
    assert_ne!(minted, lab.rubric_id);
    assert_eq!(v["rubric"]["supersedes"], json!(lab.rubric_id));
    assert_eq!(v["rubric"]["version"], 2);
    assert!((v["rubric"]["threshold"].as_f64().unwrap() - good).abs() < 1e-9);
    assert_eq!(v["threshold"]["from"].as_f64(), Some(0.8));

    let (st, stored) = admin(&app, "GET", &format!("/v1/rubrics/{minted}"), None).await;
    assert_eq!(st, StatusCode::OK, "{stored}");
    let trust = format!(
        "/v1/judges/trust?project={PROJECT}&rubric_id={minted}&judge=anthropic/claude-fable-5-2"
    );
    let (st, t) = admin(&app, "GET", &trust, None).await;
    assert_eq!(st, StatusCode::OK, "{t}");
    assert_eq!(t["trust"], "unknown", "a new version inherits nothing");

    let (st, v) = admin(&app, "POST", &accept(b), Some(json!({}))).await;
    assert_eq!(st, StatusCode::CONFLICT, "{v}");
    assert!(v["error"]["message"]
        .as_str()
        .unwrap()
        .starts_with("already_accepted"));
    let (_, got) = admin(&app, "GET", &format!("/v1/label-splits/{b}"), None).await;
    assert_eq!(got["split"]["accepted_rubric_id"], json!(minted));
    no_calibration(&app).await;
}
