//! Lab #1, re-measured with no label anybody typed (track residue, R2).
//!
//! `lt demo` turns the maintainers' triage of the recorded run into *hand labels*. Here it arrives
//! as outcomes (see `tests_lab_fixture`), the policy `github-labels` v1 derives the labels (kind
//! equal, sig a member of sigs), and the judge is calibrated against them. The numbers must be the
//! ones `docs/LAB.md` publishes: 100 pass and 44 fail, the judge passing 21 of the 44, κ 0.572,
//! untrusted for `kappa_below_bar`.

use axum::http::StatusCode;
use serde_json::{json, Value};

use lighttrack_store::Store;

use crate::outcome_trust::OutcomeTrustMode;
use crate::tests_lab_fixture::{
    call, compute_body, ok, seed_lab, LabEvent, ADMIN, LAB_DIMENSION, LAB_POLICY, LAB_RUBRIC,
};

fn kappa(v: &Value) -> f64 {
    v["metrics"]["kappa"].as_f64().expect("kappa")
}

#[tokio::test]
async fn lab_one_is_reproduced_from_outcomes_with_no_hand_label() {
    let (lab, derived) = seed_lab("triage").await;
    assert_eq!(lab.events.len(), 144);
    let distinct = |f: fn(&LabEvent) -> &str| {
        let mut v: Vec<&str> = lab.events.iter().map(f).collect();
        v.sort_unstable();
        v.dedup();
        v.len()
    };
    assert_eq!((distinct(|e| &e.item), distinct(|e| &e.target)), (36, 4));
    assert_eq!(derived["outcomes"], 144, "{derived}");
    assert_eq!(derived["settled"], 144, "{derived}");
    assert_eq!(derived["written"], 144, "{derived}");
    assert_eq!(
        (&derived["pass"], &derived["fail"]),
        (&json!(100), &json!(44))
    );
    for k in [
        "pending",
        "no_signal",
        "unusable",
        "unresolved",
        "ambiguous",
    ] {
        assert_eq!(derived[k], 0, "{k}: {derived}");
    }
    assert_eq!(derived["labeler"], "outcome:github-labels@v1");

    // The judge against the world, unversioned source: pinned to the newest version, v1.
    let source = "outcome:github-labels";
    let c = ok(
        &lab.app,
        "POST",
        "/v1/calibrations/compute",
        ADMIN,
        compute_body(&lab, Some(source)),
    )
    .await;
    let m = &c["metrics"];
    assert_eq!(c["label_source"], "outcome:github-labels@v1", "{c}");
    assert_eq!(m["n"], 144, "{c}");
    assert_eq!(
        (&m["human_pass"], &m["human_fail"]),
        (&json!(100), &json!(44))
    );
    assert!((kappa(&c) - 0.572).abs() < 0.0005, "kappa {}", kappa(&c));
    assert_eq!(c["trust"], "untrusted", "{c}");
    let reasons = c["trust_reasons"].as_array().expect("reasons");
    assert_eq!(reasons.len(), 1, "{c}");
    assert!(
        reasons[0]
            .as_str()
            .is_some_and(|r| r.starts_with("kappa_below_bar")),
        "{c}"
    );
    assert_eq!(c["calibration"]["label_source"], "outcome:github-labels@v1");
    assert_eq!(c["calibration"]["provenance"], "server_computed");

    // The page `lt outcomes status` prints.
    let uri = "/v1/outcomes/coverage?project=triage";
    let (st, cov) = call(&lab.app, "GET", uri, &lab.key, None).await;
    assert_eq!(st, StatusCode::OK, "{cov}");
    assert_eq!(cov["policy"]["name"], LAB_POLICY, "{cov}");
    assert_eq!(
        (&cov["answers"], &cov["outcomes"]),
        (&json!(144), &json!(144))
    );
    assert_eq!((&cov["settled"], &cov["pending"]), (&json!(144), &json!(0)));
    assert_eq!(cov["signals"][0]["signal"], "labels_applied");
    assert_eq!(cov["signals"][0]["meaning"], "reference");
    assert_eq!(
        cov["derived"],
        json!({ "labeler": "outcome:github-labels@v1",
                                       "labels": 144, "pass": 100, "fail": 44 })
    );
    let a = &cov["agreement"][0];
    assert_eq!(a["judge"], lab.judge.as_str(), "{cov}");
    assert_eq!(
        (&a["judge_passes_corrected"], &a["corrected"]),
        (&json!(21), &json!(44))
    );
    assert_eq!(a["trust"], "untrusted");
    assert_eq!(cov["hand_labels"], 0, "nobody typed a label: {cov}");

    // One person disagrees with the world on one answer, after the fact (so their label is the
    // newest on that event).
    let first = &lab.events[0];
    let (st, labels) = call(
        &lab.app,
        "GET",
        &format!("/v1/labels?project=triage&subject=event:{}", first.id),
        ADMIN,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{labels}");
    let was = labels["labels"][0]["value"]
        .as_f64()
        .expect("derived value");
    let hand = json!({
        "project_id": "triage", "subject": format!("event:{}", first.id),
        "rubric_id": LAB_RUBRIC, "value": 1.0 - was,
        "dimensions": [{ "key": LAB_DIMENSION, "value": 1.0 - was, "weight": 1.0 }],
        "labeler": "a-reviewer",
    });
    ok(&lab.app, "POST", "/v1/labels", ADMIN, hand).await;

    // The outcome-sourced kappa does not move...
    let mut dry = compute_body(&lab, Some(source));
    dry["dry_run"] = json!(true);
    let again = ok(&lab.app, "POST", "/v1/calibrations/compute", ADMIN, dry).await;
    assert_eq!(
        kappa(&again),
        kappa(&c),
        "the hand label leaked into the outcome kappa"
    );
    assert_eq!(again["scanned"]["labels"], 144, "{again}");
    // ...and the human-sourced computation sees exactly that one label.
    let human = ok(
        &lab.app,
        "POST",
        "/v1/calibrations/compute",
        ADMIN,
        compute_body(&lab, None),
    )
    .await;
    assert_eq!(human["label_source"], "human", "{human}");
    assert_eq!(human["scanned"]["labels"], 1, "{human}");
    assert_eq!(human["metrics"]["n"], 1, "{human}");
    assert_eq!(
        human["recorded"], false,
        "one pair is not a measurement: {human}"
    );

    // Trust: the human-sourced verdict is still "never measured"; the outcome-sourced one is
    // reported beside it and decides nothing...
    let trust_uri = format!(
        "/v1/judges/trust?project=triage&judge={}&rubric_id={LAB_RUBRIC}&dimension={LAB_DIMENSION}",
        lab.judge.replace('/', "%2F")
    );
    let (st, t) = call(&lab.app, "GET", &trust_uri, &lab.key, None).await;
    assert_eq!(st, StatusCode::OK, "{t}");
    assert_eq!(t["trust"], "unknown", "{t}");
    assert!(t.get("label_source").is_none_or(Value::is_null), "{t}");
    assert_eq!(t["outcome_trust"]["trust"], "untrusted", "{t}");
    assert_eq!(
        t["outcome_trust"]["label_source"],
        "outcome:github-labels@v1"
    );
    // ...unless asked for outright, or the server is told outcome trust may gate.
    let (_, o) = call(
        &lab.app,
        "GET",
        &format!("{trust_uri}&source=outcome"),
        &lab.key,
        None,
    )
    .await;
    assert_eq!(
        (&o["trust"], &o["label_source"]),
        (&json!("untrusted"), &json!("outcome:github-labels@v1"))
    );
    let mut gating = lab.state.clone();
    gating.outcome_trust = OutcomeTrustMode::Gate;
    let (_, g) = call(
        &crate::build_router(gating),
        "GET",
        &trust_uri,
        &lab.key,
        None,
    )
    .await;
    assert_eq!(g["trust"], "untrusted", "{g}");
    assert_eq!(g["label_source"], "outcome:github-labels@v1", "{g}");
    let (_, bad) = call(
        &lab.app,
        "GET",
        &format!("{trust_uri}&source=vibes"),
        &lab.key,
        None,
    )
    .await;
    assert_eq!(bad["error"]["code"], "bad_request", "{bad}");

    // The ledger itself: 144 derived labels and the one a person entered, each saying who.
    let stored = lab
        .store
        .list_labels(&lighttrack_core::LabelFilter {
            project: Some("triage".to_string()),
            limit: lighttrack_core::LabelFilter::MAX_LIMIT,
            ..Default::default()
        })
        .expect("labels");
    assert_eq!(stored.len(), 145);
    let derived: Vec<_> = stored
        .iter()
        .filter(|l| l.labeler == "outcome:github-labels@v1")
        .collect();
    assert_eq!(derived.len(), 144);
    assert!(derived
        .iter()
        .all(|l| l.id.starts_with("ol-") && l.id.len() == 35));
    assert!(
        derived
            .iter()
            .all(|l| l.note.as_deref().is_some_and(|n| n.contains("\"sigs\""))),
        "the reference travels in the note"
    );
}
