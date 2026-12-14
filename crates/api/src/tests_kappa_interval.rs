//! Labels on benchmark cells reach a calibration, and the record says how far its κ could move.

use axum::http::StatusCode;
use serde_json::json;

use crate::redact::Redactor;
use crate::tests_ingest::setup;
use crate::tests_lab::{admin, label_all, seed, PROJECT};

/// Every cell of the recorded run labelled with `score:<id>`: the server pairs them, measures the
/// overall verdict at the rubric's own 0.8, and puts a by-case interval on the record.
#[tokio::test]
async fn score_subject_labels_calibrate_a_benchmark_and_the_record_carries_an_interval() {
    let (state, store) = setup(Redactor::off());
    let lab = seed(&store, "claude-fable-5-2");
    label_all(&store, &lab);
    let app = crate::build_router(state);

    // The seed is what a compare run leaves: a matrix naming its runs, and a label per verdict.
    let (_, matrix) = admin(
        &app,
        "GET",
        &format!("/v1/benchmarks/{}/matrices/latest", lab.benchmark_id),
        None,
    )
    .await;
    assert_eq!(matrix["id"], json!(lab.matrix_id), "{matrix}");
    let first = lab.score_of(1, "claude/opus@low");
    let (_, on_cell) = admin(
        &app,
        "GET",
        &format!("/v1/labels?project={PROJECT}&subject=score:{first}"),
        None,
    )
    .await;
    assert_eq!(
        on_cell["labels"].as_array().map(Vec::len),
        Some(1),
        "{on_cell}"
    );

    let (st, v) = admin(
        &app,
        "POST",
        "/v1/calibrations/compute",
        Some(json!({ "project_id": PROJECT, "judge": "claude-fable-5-2",
                     "rubric_id": lab.rubric_id })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let m = &v["metrics"];
    assert_eq!(m["n"], 144, "{v}");
    assert_eq!(m["threshold"], 0.8, "the rubric's own pass line");
    assert_eq!(
        (m["human_pass"].as_u64(), m["judge_pass"].as_u64()),
        (Some(100), Some(118))
    );
    assert!((m["kappa"].as_f64().unwrap() - 0.5934).abs() < 5e-5, "{m}");
    assert_eq!(v["skips"]["unanchored_verdicts"], 0, "{v}");
    assert_eq!(v["trust"], "untrusted", "κ 0.593 is below the 0.6 bar");

    // Resampled by case: 36 clusters, not 144 independent pairs.
    let iv = &v["interval"];
    let (lo, hi) = (iv["lo"].as_f64().unwrap(), iv["hi"].as_f64().unwrap());
    assert!(
        (0.33..=0.39).contains(&lo) && (0.76..=0.82).contains(&hi),
        "{iv}"
    );
    assert_eq!(iv["decided"], "undecided");
    assert_eq!(iv["method"], "bootstrap_by_case");
    assert_eq!(v["calibration"]["kappa_lo"], iv["lo"]);
    assert_eq!(v["calibration"]["kappa_hi"], iv["hi"]);

    // The gate reads the same record, interval included, through the benchmark's bare judge name.
    let (_, gate) = admin(
        &app,
        "GET",
        &format!("/v1/benchmarks/{}/gate", lab.benchmark_id),
        None,
    )
    .await;
    assert_eq!(gate["judge_trust"]["trust"], "untrusted", "{gate}");
    assert_eq!(
        gate["judge_trust"]["interval"]["decided"], "undecided",
        "{gate}"
    );
    assert_eq!(gate["judge_trust"]["interval"]["lo"], iv["lo"]);

    // The same computation twice gives the same interval: seeded from the subjects, no clock.
    let (_, again) = admin(
        &app,
        "POST",
        "/v1/calibrations/compute",
        Some(
            json!({ "project_id": PROJECT, "judge": "anthropic/claude-fable-5-2",
                     "rubric_id": lab.rubric_id, "dry_run": true }),
        ),
    )
    .await;
    assert_eq!(again["interval"], v["interval"], "{again}");
}

/// A calibration a client posts cannot carry an interval or a session: the server saw no pairs.
#[tokio::test]
async fn a_posted_calibration_keeps_no_interval() {
    let (state, _store) = setup(Redactor::off());
    let app = crate::build_router(state);
    let (st, v) = admin(
        &app,
        "POST",
        "/v1/calibrations",
        Some(
            json!({ "project_id": PROJECT, "judge": "anthropic/haiku", "rubric_id": "rb",
                     "kappa": 0.9, "pearson": 0.9, "mae": 0.1, "rmse": 0.1, "n": 40,
                     "kappa_bar": 0.6, "trusted": false, "human_pass": 20, "judge_pass": 20,
                     "kappa_lo": 0.85, "kappa_hi": 0.95, "session_id": "s1" }),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    for k in ["kappa_lo", "kappa_hi", "session_id"] {
        assert!(v.get(k).is_none(), "{k} survived on a client claim: {v}");
    }
    let (_, t) = admin(
        &app,
        "GET",
        "/v1/judges/trust?project=p1&rubric_id=rb&judge=haiku",
        None,
    )
    .await;
    assert_eq!(t["trust"], "trusted", "{t}");
    assert!(t.get("interval").is_none(), "{t}");
}
