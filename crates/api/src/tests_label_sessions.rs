//! A label session over the recorded issue-triage run: the queue the server samples, what a blind
//! labeler is shown, and the three ways a session ends.

use axum::http::StatusCode;
use axum::Router;
use serde_json::{json, Value};

use lighttrack_core::kappa_interval::{kappa, Strata};
use lighttrack_core::IntervalPair;

use crate::redact::Redactor;
use crate::tests_ingest::setup;
use crate::tests_lab::{admin, seed, Lab, PROJECT};

async fn open(app: &Router, lab: &Lab, extra: Value) -> Value {
    let mut body = json!({ "project_id": PROJECT, "benchmark_id": lab.benchmark_id,
                           "labeler": "maintainer" });
    for (k, v) in extra.as_object().expect("object") {
        body[k] = v.clone();
    }
    let (st, v) = admin(app, "POST", "/v1/label-sessions", Some(body)).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    v
}

/// The verdict ids of a session's queue, in the order asked.
fn queue(session: &Value) -> Vec<String> {
    session["queue"]
        .as_array()
        .expect("queue")
        .iter()
        .map(|q| q["score_id"].as_str().expect("score_id").to_string())
        .collect()
}

async fn answer(app: &Router, session: &str, score_id: &str, pass: bool) -> (StatusCode, Value) {
    admin(
        app,
        "POST",
        "/v1/labels",
        Some(
            json!({ "project_id": PROJECT, "subject": format!("score:{score_id}"),
                     "value": if pass { 1.0 } else { 0.0 }, "pass": pass,
                     "labeler": "maintainer", "session_id": session }),
        ),
    )
    .await
}

async fn calibrations(app: &Router) -> Vec<Value> {
    let (_, v) = admin(
        app,
        "GET",
        &format!("/v1/calibrations?project={PROJECT}"),
        None,
    )
    .await;
    v["calibrations"].as_array().expect("calibrations").clone()
}

async fn finish(app: &Router, session: &str) -> Value {
    let (st, v) = admin(
        app,
        "POST",
        &format!("/v1/label-sessions/{session}/finish"),
        Some(json!({ "project_id": PROJECT })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    v
}

/// Every key anywhere in a JSON value.
fn keys(v: &Value, out: &mut Vec<String>) {
    match v {
        Value::Object(o) => {
            for (k, v) in o {
                out.push(k.clone());
                keys(v, out);
            }
        }
        Value::Array(a) => a.iter().for_each(|v| keys(v, out)),
        _ => {}
    }
}

#[tokio::test]
async fn a_session_pins_forty_cells_and_shows_a_blind_labeler_nothing_of_the_judge() {
    let (state, store) = setup(Redactor::off());
    let lab = seed(&store, "claude-fable-5-2");
    let app = crate::build_router(state);

    let s = open(&app, &lab, json!({})).await;
    assert_eq!(s["strata"], json!({ "judge_fail": 26, "judge_pass": 118 }));
    let q = queue(&s);
    assert_eq!(q.len(), 40);
    assert_eq!(q.iter().filter(|id| lab.judge_pass(id)).count(), 20);
    assert_eq!(
        s["judge"], "anthropic/claude-fable-5-2",
        "the canonical key"
    );
    assert_eq!(s["threshold"], 0.8, "the rubric's own line");
    assert_eq!((&s["blind"], &s["status"]), (&json!(true), &json!("open")));
    assert_eq!(
        s["excluded"],
        json!({ "no_candidate": 0, "already_labelled": 0 })
    );
    let sid = s["id"].as_str().unwrap();

    let (st, next) = admin(&app, "GET", &format!("/v1/label-sessions/{sid}/next"), None).await;
    assert_eq!(st, StatusCode::OK, "{next}");
    let item = &next["item"];
    assert_eq!(item["subject"], json!(format!("score:{}", q[0])));
    assert_eq!((&item["position"], &item["total"]), (&json!(1), &json!(40)));
    assert!(item["candidate"].as_str().is_some_and(|c| !c.is_empty()));
    assert!(item["input"].as_str().unwrap().starts_with("Title: issue"));
    assert!(item["rubric"]["criteria"][0]["description"].is_string());
    let mut seen = Vec::new();
    keys(&next, &mut seen);
    for forbidden in [
        "value",
        "pass",
        "reasoning",
        "scored_by",
        "stratum",
        "judge",
    ] {
        assert!(
            !seen.iter().any(|k| k == forbidden),
            "a blind item names `{forbidden}`: {next}"
        );
    }
    // `after` skips ahead and wraps around.
    let (_, skipped) = admin(
        &app,
        "GET",
        &format!("/v1/label-sessions/{sid}/next?after=1"),
        None,
    )
    .await;
    assert_eq!(skipped["item"]["position"], 2);
    let (_, wrapped) = admin(
        &app,
        "GET",
        &format!("/v1/label-sessions/{sid}/next?after=40"),
        None,
    )
    .await;
    assert_eq!(wrapped["item"]["position"], 1);

    // A cell outside the queue cannot join the sample after the fact.
    let outside = lab
        .score_ids
        .iter()
        .find(|id| !q.contains(id))
        .expect("104 cells are outside");
    let (st, v) = answer(&app, sid, outside, true).await;
    assert_eq!(st, StatusCode::CONFLICT, "{v}");
    let (st, _) = answer(&app, "no-such-session", &q[0], true).await;
    assert_eq!(st, StatusCode::NOT_FOUND);

    // An answer is stamped with its session and is answered once.
    let (st, l) = answer(&app, sid, &q[0], true).await;
    assert_eq!(st, StatusCode::OK, "{l}");
    assert_eq!(l["session_id"], json!(sid));
    assert_eq!(l["rubric_id"], json!(lab.rubric_id));
    let (st, _) = answer(&app, sid, &q[0], false).await;
    assert_eq!(st, StatusCode::CONFLICT);
    let (_, mine) = admin(
        &app,
        "GET",
        &format!("/v1/labels?project={PROJECT}&session_id={sid}"),
        None,
    )
    .await;
    assert_eq!(mine["labels"].as_array().map(Vec::len), Some(1));
    let (_, listed) = admin(
        &app,
        "GET",
        &format!("/v1/label-sessions?project={PROJECT}"),
        None,
    )
    .await;
    assert_eq!(listed["sessions"][0]["id"], json!(sid));

    // A second session leaves the labelled cell out and says so.
    let again = open(&app, &lab, json!({ "budget": 10 })).await;
    assert_eq!(again["excluded"]["already_labelled"], 1);
    assert_eq!(queue(&again).len(), 10);
    assert!(!queue(&again).contains(&q[0]));
}

#[tokio::test]
async fn partial_answers_write_nothing_and_a_whole_queue_writes_exactly_one_record() {
    let (state, store) = setup(Redactor::off());
    let lab = seed(&store, "claude-fable-5-2");
    let app = crate::build_router(state);
    let s = open(&app, &lab, json!({})).await;
    let (sid, q) = (s["id"].as_str().unwrap(), queue(&s));

    // Ten answers that agree with the judge: κ is as good as it gets, and nothing is written.
    for id in &q[..10] {
        let (st, v) = answer(&app, sid, id, lab.judge_pass(id)).await;
        assert_eq!(st, StatusCode::OK, "{v}");
    }
    let early = finish(&app, sid).await;
    assert_eq!(
        (&early["answered"], &early["remaining"]),
        (&json!(10), &json!(30))
    );
    assert_eq!(early["recorded"], false);
    assert_eq!(early["not_recorded"], "unanswered");
    assert_eq!(early["next"]["step"], "continue");
    assert!(
        early.get("kappa").is_none() && early.get("table").is_none(),
        "a blind labeler is not shown where kappa stands mid-session: {early}"
    );
    assert!(calibrations(&app).await.is_empty());

    // The rest, by the recording's human rule.
    for id in &q[10..] {
        let (st, v) = answer(&app, sid, id, lab.human_pass(id)).await;
        assert_eq!(st, StatusCode::OK, "{v}");
    }
    let done = finish(&app, sid).await;
    assert_eq!(
        (&done["answered"], &done["remaining"]),
        (&json!(40), &json!(0))
    );
    assert_eq!(done["recorded"], true, "{done}");
    let rec = &done["calibration"];
    assert_eq!(rec["session_id"], json!(sid));
    assert_eq!(rec["provenance"], "server_computed");
    assert_eq!(rec["n"], 40);
    assert_eq!(rec["evidence"]["threshold"], 0.8);

    // κ is the population-weighted one: 20 answers stand for 26 cells, 20 for 118.
    let pairs: Vec<IntervalPair> = q
        .iter()
        .enumerate()
        .map(|(i, id)| IntervalPair {
            subject: id.clone(),
            cluster: String::new(),
            judge_pass: lab.judge_pass(id),
            human_pass: if i < 10 {
                lab.judge_pass(id)
            } else {
                lab.human_pass(id)
            },
        })
        .collect();
    let strata = Strata {
        judge_fail: 26,
        judge_pass: 118,
    };
    let weighted = kappa(&pairs, Some(&strata)).expect("weighted kappa");
    let plain = kappa(&pairs, None).expect("plain kappa");
    assert!(
        (rec["kappa"].as_f64().unwrap() - weighted).abs() < 1e-9,
        "{rec}"
    );
    assert!((weighted - plain).abs() > 1e-6, "the weights must matter");
    assert_eq!(done["kappa"], rec["kappa"]);
    assert!(done["table"]["pass_pass"].is_number());

    assert_eq!(calibrations(&app).await.len(), 1);
    let again = finish(&app, sid).await;
    assert_eq!(again["calibration"]["id"], rec["id"], "{again}");
    assert_eq!(
        calibrations(&app).await.len(),
        1,
        "a second finish writes nothing"
    );

    // The gate now reads this record, and an ended session takes no more answers.
    let (_, gate) = admin(
        &app,
        "GET",
        &format!("/v1/benchmarks/{}/gate", lab.benchmark_id),
        None,
    )
    .await;
    assert_eq!(
        gate["judge_trust"]["calibration"]["id"], rec["id"],
        "{gate}"
    );
    assert_eq!(done["trust"]["trust"], gate["judge_trust"]["trust"]);
    let (_, read) = admin(&app, "GET", &format!("/v1/label-sessions/{sid}"), None).await;
    assert_eq!(read["session"]["status"], "finished");
    assert_eq!(read["session"]["calibration_id"], rec["id"]);
    let (st, _) = answer(&app, sid, &q[0], true).await;
    assert_eq!(st, StatusCode::CONFLICT);
}

#[tokio::test]
async fn a_session_that_showed_the_judge_never_writes_a_calibration() {
    let (state, store) = setup(Redactor::off());
    let lab = seed(&store, "claude-fable-5-2");
    let app = crate::build_router(state);
    let s = open(&app, &lab, json!({ "blind": false, "budget": 20 })).await;
    let (sid, q) = (s["id"].as_str().unwrap(), queue(&s));
    let (_, next) = admin(&app, "GET", &format!("/v1/label-sessions/{sid}/next"), None).await;
    assert!(
        next["item"]["judge"]["reasoning"].is_string(),
        "a non-blind item shows the judge: {next}"
    );
    for id in &q {
        answer(&app, sid, id, lab.judge_pass(id)).await;
    }
    let done = finish(&app, sid).await;
    assert_eq!(done["recorded"], false);
    assert_eq!(done["not_recorded"], "not_blind");
    assert_eq!(done["kappa"], 1.0, "{done}");
    assert!(calibrations(&app).await.is_empty());
    let (_, read) = admin(&app, "GET", &format!("/v1/label-sessions/{sid}"), None).await;
    assert_eq!(read["session"]["status"], "finished");
    assert!(read["session"].get("calibration_id").is_none());
}

/// A labeler who fails every cell the judge passed: after a handful of answers no agreement on
/// the rest could clear the bar, and the session stops instead of asking for forty.
#[tokio::test]
async fn a_judge_that_cannot_clear_the_bar_is_stopped_early_and_recorded_untrusted() {
    let (state, store) = setup(Redactor::off());
    let lab = seed(&store, "claude-fable-5-2");
    let app = crate::build_router(state);
    let s = open(&app, &lab, json!({})).await;
    let sid = s["id"].as_str().unwrap();

    let mut asked = 0;
    let stop = loop {
        let (_, next) = admin(&app, "GET", &format!("/v1/label-sessions/{sid}/next"), None).await;
        if next["item"].is_null() {
            break next;
        }
        let id = next["item"]["subject"]
            .as_str()
            .and_then(|s| s.strip_prefix("score:"))
            .expect("subject")
            .to_string();
        // Fail what the judge passed; agree with what it failed.
        let (st, v) = answer(&app, sid, &id, false).await;
        assert_eq!(st, StatusCode::OK, "{v}");
        asked += 1;
        assert!(asked <= 40, "the queue ended without a stop");
    };
    assert_eq!(stop["stop"], "futile", "{stop}");
    assert!(asked < 40, "stopped after {asked} answers");
    assert_eq!(stop["labels_saved"], json!(40 - asked));

    let done = finish(&app, sid).await;
    assert_eq!(done["next"]["step"], "stop");
    assert_eq!(done["labels_saved"], json!(40 - asked));
    assert_eq!(done["recorded"], true, "{done}");
    assert_eq!(done["calibration"]["trusted"], false);
    assert_eq!(done["trust"]["trust"], "untrusted");
    assert!(done["calibration"]["kappa"].as_f64().unwrap() < 0.6);
    let (_, read) = admin(&app, "GET", &format!("/v1/label-sessions/{sid}"), None).await;
    assert_eq!(read["session"]["status"], "stopped");
    assert_eq!(read["session"]["stop_reason"], "futile");
    assert_eq!(calibrations(&app).await.len(), 1);
}

#[tokio::test]
async fn the_overall_verdict_is_read_at_the_rubrics_own_line() {
    let (state, store) = setup(Redactor::off());
    let lab = seed(&store, "claude-fable-5-2");
    let app = crate::build_router(state);
    let (st, v) = admin(
        &app,
        "POST",
        "/v1/label-sessions",
        Some(
            json!({ "project_id": PROJECT, "benchmark_id": lab.benchmark_id,
                     "labeler": "m", "threshold": 0.9 }),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "{v}");
    assert!(v.to_string().contains("threshold_not_rubric"), "{v}");
    // A dimension has no stored line, so it takes the caller's.
    let s = open(
        &app,
        &lab,
        json!({ "dimension": "triage_correct", "threshold": 0.5, "budget": 8 }),
    )
    .await;
    assert_eq!(s["threshold"], 0.5);
    assert_eq!(s["dimension"], "triage_correct");
    let (st, _) = admin(
        &app,
        "POST",
        "/v1/label-sessions",
        Some(json!({ "project_id": PROJECT, "benchmark_id": "nope", "labeler": "m" })),
    )
    .await;
    assert_eq!(st, StatusCode::NOT_FOUND);
}
