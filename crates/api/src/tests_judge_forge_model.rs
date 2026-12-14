//! Judge model candidates over the recorded issue-triage run: what a candidate judge is shown,
//! and the trial its posted verdicts earn. Expected numbers are recomputed from the fixture.

use axum::http::StatusCode;
use axum::Router;
use serde_json::{json, Value};

use lighttrack_core::case_key::case_key;
use lighttrack_core::{canonical_judge_key, half_of, kappa_at, ForgePair, SplitHalf};

use crate::redact::Redactor;
use crate::tests_ingest::setup;
use crate::tests_lab::{admin, call, label_all, seed, Lab, PROJECT};

const STOCK: &str = "claude-fable-5-2";
const CANDIDATE: &str = "openai/gpt-x@high";

/// The train half by the fixture and the split rule: `(score_id, human, stock judge value)`.
fn train(lab: &Lab) -> Vec<(String, f64, f64)> {
    lab.fixture
        .cells
        .iter()
        .enumerate()
        .filter(|(_, c)| {
            half_of(&lab.rubric_id, &case_key(&lab.benchmark_id, c.case_index)) == SplitHalf::Train
        })
        .map(|(i, c)| {
            (
                lab.score_ids[i].clone(),
                f64::from(u8::from(c.human_pass)),
                c.overall,
            )
        })
        .collect()
}

/// κ on the train half of a judge that gives `value(human, stock)` on each item.
fn expected_kappa(lab: &Lab, value: fn(f64, f64) -> f64) -> Option<f64> {
    let pairs: Vec<ForgePair> = lab
        .fixture
        .cells
        .iter()
        .enumerate()
        .map(|(i, c)| {
            let human = f64::from(u8::from(c.human_pass));
            ForgePair {
                subject: format!("score:{}", lab.score_ids[i]),
                case_key: case_key(&lab.benchmark_id, c.case_index),
                human,
                judge: value(human, c.overall),
            }
        })
        .filter(|p| half_of(&lab.rubric_id, &p.case_key) == SplitHalf::Train)
        .collect();
    kappa_at(&pairs, lab.fixture.threshold, lab.fixture.threshold).kappa
}

async fn split(app: &Router, lab: &Lab) -> String {
    let body = json!({ "project_id": PROJECT, "rubric_id": lab.rubric_id, "judge": STOCK });
    let (st, v) = admin(app, "POST", "/v1/label-splits", Some(body)).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    v["split"]["id"].as_str().expect("split id").to_string()
}

async fn post_trial(app: &Router, split_id: &str, extra: Value) -> (StatusCode, Value) {
    let mut body = json!({ "project_id": PROJECT, "split_id": split_id });
    for (k, v) in extra.as_object().expect("object") {
        body[k] = v.clone();
    }
    admin(app, "POST", "/v1/judge-trials", Some(body)).await
}

fn verdicts(items: &[(String, f64, f64)], value: fn(f64, f64) -> f64) -> Value {
    items
        .iter()
        .map(|(id, human, stock)| json!({ "score_id": id, "value": value(*human, *stock) }))
        .collect()
}

async fn stored_trials(app: &Router, split_id: &str) -> Vec<Value> {
    let uri = format!("/v1/judge-trials?project={PROJECT}&split_id={split_id}");
    let (_, v) = admin(app, "GET", &uri, None).await;
    v["trials"].as_array().expect("trials").clone()
}

/// Every key anywhere in a JSON value.
fn keys(v: &Value, out: &mut Vec<String>) {
    match v {
        Value::Object(o) => o.iter().for_each(|(k, v)| {
            out.push(k.clone());
            keys(v, out);
        }),
        Value::Array(a) => a.iter().for_each(|v| keys(v, out)),
        _ => {}
    }
}

#[tokio::test]
async fn a_candidate_judge_is_shown_the_train_half_and_nothing_of_the_labels_or_the_stock_judge() {
    let (state, store) = setup(Redactor::off());
    let lab = seed(&store, STOCK);
    label_all(&store, &lab);
    let app = crate::build_router(state);
    let sid = split(&app, &lab).await;

    let uri = format!("/v1/label-splits/{sid}/items?project={PROJECT}");
    let (st, _) = call(&app, None, "GET", &uri, None).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);
    let (st, v) = admin(&app, "GET", &uri, None).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["half"], "train");
    assert_eq!(v["unservable"], json!({ "no_candidate": 0, "no_case": 0 }));

    let want = train(&lab);
    let items = v["items"].as_array().expect("items");
    assert_eq!(items.len(), want.len(), "the train half, whole");
    for it in items {
        let id = it["score_id"].as_str().expect("score_id");
        assert!(
            want.iter().any(|(w, _, _)| w == id),
            "a sealed-half verdict was served: {it}"
        );
        assert!(it["input"]
            .as_str()
            .is_some_and(|s| s.starts_with("Title: issue")));
        assert!(it["candidate"].as_str().is_some_and(|s| !s.is_empty()));
    }
    let mut seen = Vec::new();
    keys(&v, &mut seen);
    for banned in [
        "human",
        "label",
        "pass",
        "value",
        "judge",
        "reasoning",
        "scored_by",
        "kappa",
    ] {
        assert!(
            !seen.iter().any(|k| k == banned),
            "`{banned}` reached a candidate judge: {v}"
        );
    }
}

/// The trial's κ is the agreement of the verdicts that were posted, computed against labels the
/// caller never saw: a judge that always sides with the human scores 1, and one that repeats the
/// stock judge scores exactly what the stock judge does.
#[tokio::test]
async fn a_judge_models_trial_is_the_agreement_of_the_verdicts_it_posted() {
    let (state, store) = setup(Redactor::off());
    let lab = seed(&store, STOCK);
    label_all(&store, &lab);
    let app = crate::build_router(state);
    let sid = split(&app, &lab).await;
    let items = train(&lab);
    let stock_kappa = expected_kappa(&lab, |_, stock| stock).expect("stock kappa");

    let body =
        json!({ "judge": CANDIDATE, "verdicts": verdicts(&items, |h, _| h), "cost_usd": 1.25 });
    let (st, v) = post_trial(&app, &sid, body).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let t = &v["trials"][0];
    assert_eq!(t["kind"], "judge_model");
    assert_eq!(t["half"], "train");
    assert_eq!(t["candidate"]["judge"], canonical_judge_key(CANDIDATE));
    assert_eq!(t["candidate"]["spec"], CANDIDATE);
    assert_eq!(t["kappa"], 1.0, "{v}");
    assert_eq!(t["n"], json!(items.len()));
    assert_eq!(t["cost_usd"], 1.25);
    let same = v["stock_on_same"]["kappa"]
        .as_f64()
        .expect("stock on the same items");
    assert!((same - stock_kappa).abs() < 1e-9, "{same} vs {stock_kappa}");

    let body = json!({ "judge": "anthropic/echo", "verdicts": verdicts(&items, |_, s| s) });
    let (st, echo) = post_trial(&app, &sid, body).await;
    assert_eq!(st, StatusCode::OK, "{echo}");
    let k = echo["trials"][0]["kappa"].as_f64().expect("kappa");
    assert!((k - stock_kappa).abs() < 1e-9, "{k} vs {stock_kappa}");

    let stored = stored_trials(&app, &sid).await;
    assert_eq!(stored.len(), 2);
    assert!(stored.iter().all(|t| t["kind"] == "judge_model"));
    let (_, cals) = admin(
        &app,
        "GET",
        &format!("/v1/calibrations?project={PROJECT}"),
        None,
    )
    .await;
    assert_eq!(cals["calibrations"], json!([]), "a trial certifies nothing");

    // A judge that passes everything has no agreement to report, and no row pretends it has.
    let body = json!({ "judge": "openai/yes", "verdicts": verdicts(&items, |_, _| 1.0) });
    let (st, yes) = post_trial(&app, &sid, body).await;
    assert_eq!(st, StatusCode::OK, "{yes}");
    assert_eq!(yes["trials"], json!([]));
    assert_eq!(yes["skipped"][0]["reason"], "kappa_undefined");
    assert_eq!(stored_trials(&app, &sid).await.len(), 2);
}

#[tokio::test]
async fn a_trial_needs_exactly_one_verdict_per_train_item() {
    let (state, store) = setup(Redactor::off());
    let lab = seed(&store, STOCK);
    label_all(&store, &lab);
    let app = crate::build_router(state);
    let sid = split(&app, &lab).await;
    let items = train(&lab);
    let all = verdicts(&items, |h, _| h);
    let list = || all.as_array().expect("array").clone();

    let mut short = list();
    short.pop();
    let mut twice = list();
    twice.push(twice[0].clone());
    // A sealed-half verdict in place of a train-half one: the count is right and the set is not.
    let sealed = lab
        .score_ids
        .iter()
        .find(|id| !items.iter().any(|(t, _, _)| &t == id))
        .expect("a sealed verdict");
    let mut foreign = list();
    foreign[0] = json!({ "score_id": sealed, "value": 1.0 });
    let mut wild = list();
    wild[0]["value"] = json!(1.5);

    for (why, body) in [
        (
            "one item short",
            json!({ "judge": CANDIDATE, "verdicts": short }),
        ),
        (
            "an item twice",
            json!({ "judge": CANDIDATE, "verdicts": twice }),
        ),
        (
            "a sealed item",
            json!({ "judge": CANDIDATE, "verdicts": foreign }),
        ),
        (
            "a value over 1",
            json!({ "judge": CANDIDATE, "verdicts": wild }),
        ),
        ("no verdicts", json!({ "judge": CANDIDATE })),
        ("verdicts with no judge", json!({ "verdicts": all })),
        (
            "a judge and pass lines",
            json!({ "judge": CANDIDATE, "verdicts": all, "thresholds": [0.9] }),
        ),
    ] {
        let (st, v) = post_trial(&app, &sid, body).await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "{why}: {v}");
    }
    assert!(
        stored_trials(&app, &sid).await.is_empty(),
        "a refusal stores nothing"
    );
}

#[tokio::test]
async fn a_judge_model_trial_is_never_read_on_the_sealed_half() {
    let (state, store) = setup(Redactor::off());
    let lab = seed(&store, STOCK);
    label_all(&store, &lab);
    let app = crate::build_router(state);
    let sid = split(&app, &lab).await;
    let body = json!({ "judge": CANDIDATE, "verdicts": verdicts(&train(&lab), |h, _| h) });
    let (_, v) = post_trial(&app, &sid, body).await;
    let trial = v["trials"][0]["id"].as_str().expect("trial id");

    let (st, refused) = admin(
        &app,
        "POST",
        &format!("/v1/label-splits/{sid}/unseal"),
        Some(json!({ "project_id": PROJECT, "trial_id": trial })),
    )
    .await;
    assert_eq!(st, StatusCode::CONFLICT, "{refused}");
    let msg = refused["error"]["message"].as_str().unwrap_or_default();
    assert!(msg.contains("train-half reading only"), "{msg}");
    let uri = format!("/v1/label-splits/{sid}?project={PROJECT}");
    let (_, read) = admin(&app, "GET", &uri, None).await;
    assert!(
        read["split"].get("unsealed_at").is_none(),
        "the refusal did not spend the one look: {read}"
    );
}
