//! The runs list, the diff and the Judge page over a real in-memory store, and the diff's verdict
//! band rendered for every direction and trust: a judge nobody has shown agrees with people never
//! puts the success colour on a verdict.

use axum::http::StatusCode;
use lighttrack_core::stats::{Direction, PairedComparison};
use lighttrack_core::time::{Duration, Timestamp};
use lighttrack_core::JudgeTrust;
use serde_json::{json, Value};

use super::diff::Comparable;
use super::diff_view::verdict;
use super::status::GOOD;
use super::tests::{get, post, region};
use crate::redact::Redactor;
use crate::tests_ingest::setup;

const KEY: Option<&str> = Some("admin-secret");

fn run_body(id: &str, bid: &str, age_min: i64, status: &str, judge: &str) -> Value {
    let at = Timestamp::now() - Duration::minutes(age_min);
    json!({
        "id": id, "benchmark_id": bid, "started_at": at, "finished_at": at, "n_cases": 3,
        "mean_score": 0.6, "pass_rate": 0.66, "cost_usd": 0.0, "status": status,
        "report": { "target": "claude/haiku@low", "judge_model": judge, "rubric_id": "rub-1" }
    })
}

/// A benchmark with two finished runs of one target (A older, B newer and `passed`), three cases
/// each, and on B's case 1 both a stored candidate and an event with a different output.
async fn seed() -> (axum::Router, axum::Router, String) {
    let (state, _s) = setup(Redactor::off());
    let api = crate::build_router(state.clone());
    let app = super::router(state);
    post(&api, "/v1/projects", json!({ "id": "p1", "name": "p1" })).await;
    let b = post(
        &api,
        "/v1/projects/p1/benchmarks",
        json!({ "name": "triage", "rubric": "r", "judge_model": "judge-1" }),
    )
    .await;
    let bid = b["id"].as_str().unwrap().to_string();
    post(
        &api,
        "/v1/benchmark-runs",
        run_body("run-a", &bid, 60, "no_baseline", "judge-1"),
    )
    .await;
    post(
        &api,
        "/v1/benchmark-runs",
        run_body("run-b", &bid, 10, "passed", "judge-1"),
    )
    .await;
    post(
        &api,
        "/v1/events",
        json!({
            "id": "ev-1", "project_id": "p1", "model": "haiku", "output": "EVENT OUTPUT TEXT"
        }),
    )
    .await;
    for (run, vals) in [("run-a", [0.9, 0.2, 0.6]), ("run-b", [0.3, 0.8, 0.6])] {
        for (i, v) in vals.iter().enumerate() {
            let mut s = json!({
                "project_id": "p1", "rubric": "r", "value": v, "pass": *v >= 0.5,
                "scored_by": "judge-1", "run_id": run, "case_index": i + 1,
                "reasoning": format!("{run} reasoning {}", i + 1)
            });
            if run == "run-b" && i == 0 {
                s["event_id"] = json!("ev-1");
                s["detail"] =
                    json!({ "candidate": { "text": "CANDIDATE TEXT", "truncated": true } });
            }
            post(&api, "/v1/scores", s).await;
        }
    }
    (api, app, bid)
}

#[tokio::test]
async fn runs_diff_and_judge_render_on_seeded_data() {
    let (_api, app, bid) = seed().await;
    let (st, body, h) = get(&app, &format!("/ui/runs?benchmark={bid}"), KEY).await;
    assert_eq!(st, StatusCode::OK, "{body}");
    assert!(
        body.contains("Every run") && body.contains("run-b"),
        "{body}"
    );
    assert!(body.contains("Compare A → B"));
    assert!(
        body.contains("aria-current=\"page\""),
        "the Runs tab is marked"
    );
    assert!(
        body.contains("rs-lead") && !body.contains(GOOD),
        "a pass from an uncalibrated judge is a lead, never green"
    );
    assert!(!body.contains("every 5s"), "nothing running, so no polling");
    let csp = h.iter().find(|(k, _)| k == "content-security-policy");
    assert!(csp.is_some_and(|(_, v)| !v.contains("unsafe-inline")));

    let (st, body, _) = get(&app, &format!("/ui/diff?benchmark={bid}"), KEY).await;
    assert_eq!(st, StatusCode::OK, "{body}");
    assert!(
        body.contains("A → B") && body.contains("verdict-title"),
        "{body}"
    );
    assert!(body.contains("pass → fail") && body.contains("fail → pass"));
    assert!(!body.contains(GOOD));

    let (st, body, _) = get(&app, &format!("/ui/judge?benchmark={bid}"), KEY).await;
    assert_eq!(st, StatusCode::OK, "{body}");
    assert!(
        body.contains("The trust rule") && body.contains("judge-1"),
        "{body}"
    );
    assert!(
        body.contains("lt judges calibrate"),
        "uncalibrated shows the command"
    );
}

#[tokio::test]
async fn a_region_request_answers_the_region_only() {
    let (_api, app, bid) = seed().await;
    let runs = region(&app, &format!("/ui/runs?benchmark={bid}"), "runs").await;
    assert!(
        runs.starts_with("<section") && runs.contains("id=\"runs\"") && !runs.contains("<html"),
        "{runs}"
    );
    let cases = region(
        &app,
        &format!("/ui/diff?benchmark={bid}&filter=flipped"),
        "diff-cases",
    )
    .await;
    assert!(cases.starts_with("<section") && cases.contains("id=\"diff-cases\""));
    assert!(!cases.contains("<html") && !cases.contains("id=\"verdict\""));
}

#[tokio::test]
async fn every_new_page_asks_for_a_key_before_it_reads() {
    let (_api, app, bid) = seed().await;
    for page in ["runs", "diff", "judge"] {
        let (st, body, _) = get(&app, &format!("/ui/{page}?benchmark={bid}"), None).await;
        assert_eq!(st, StatusCode::UNAUTHORIZED, "{page}");
        assert!(body.contains("A read key is needed") && !body.contains("run-b"));
    }
}

#[tokio::test]
async fn a_running_run_keeps_the_list_polling() {
    let (api, app, bid) = seed().await;
    let mut r = run_body("run-live", &bid, 1, "running", "judge-1");
    r.as_object_mut().unwrap().remove("finished_at");
    post(&api, "/v1/benchmark-runs", r).await;
    let (_, body, _) = get(&app, &format!("/ui/runs?benchmark={bid}"), KEY).await;
    assert!(
        body.contains("hx-trigger=\"every 5s\"") && body.contains("rs-run"),
        "{body}"
    );
}

#[tokio::test]
async fn a_diff_across_two_judges_is_not_comparable_and_names_no_direction() {
    let (api, app, bid) = seed().await;
    post(
        &api,
        "/v1/benchmark-runs",
        run_body("run-c", &bid, 5, "passed", "judge-2"),
    )
    .await;
    let (st, body, _) = get(
        &app,
        &format!("/ui/diff?benchmark={bid}&a=run-b&b=run-c"),
        KEY,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(
        body.contains("Not comparable: the judge or rubric changed"),
        "{body}"
    );
    assert!(body.contains("judge: judge-1 → judge-2"));
    for word in [
        "dv-good",
        "dv-bad",
        "dv-lead",
        "dv-neutral",
        "No significant change",
    ] {
        assert!(
            !body.contains(word),
            "no direction when the instrument moved: {word}"
        );
    }
    let (st, _, _) = get(
        &app,
        &format!("/ui/diff?benchmark={bid}&a=nope&b=run-a"),
        KEY,
    )
    .await;
    assert_eq!(st, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn the_case_view_prefers_the_stored_candidate_over_the_event_output() {
    let (_api, app, bid) = seed().await;
    let drill = region(
        &app,
        &format!("/ui/?benchmark={bid}&run=run-b&case=1"),
        "case-body-1",
    )
    .await;
    assert!(
        drill.contains("CANDIDATE TEXT") && drill.contains("truncated"),
        "{drill}"
    );
    assert!(!drill.contains("EVENT OUTPUT TEXT"), "{drill}");

    let diff = region(
        &app,
        &format!("/ui/diff?benchmark={bid}&a=run-a&b=run-b"),
        "dcase-body-1",
    )
    .await;
    assert!(diff.contains("CANDIDATE TEXT") && !diff.contains("EVENT OUTPUT TEXT"));
    assert!(diff.contains("run-a reasoning 1") && diff.contains("run-b reasoning 1"));
    assert!(
        diff.contains("Answer not stored for this run"),
        "A stored no answer"
    );
}

fn cmp(direction: Direction) -> PairedComparison {
    PairedComparison {
        direction,
        paired_cases: 30,
        dropped: 2,
        mean_delta: Some(if direction == Direction::Worse {
            -0.12
        } else {
            0.12
        }),
        p_value: Some(0.004),
        alpha: 0.05,
        reason: Some("2 cases were in only one run".into()),
    }
}

#[test]
fn the_verdict_band_greens_only_a_trusted_judge_saying_better() {
    let all = [
        Direction::Better,
        Direction::Worse,
        Direction::NoSignificantChange,
        Direction::Unpairable,
    ];
    for d in all {
        for t in [
            JudgeTrust::Trusted,
            JudgeTrust::Untrusted,
            JudgeTrust::Unknown,
        ] {
            let html = verdict(&cmp(d), &Comparable::Yes, t, "/ui/judge").into_string();
            let green = d == Direction::Better && t == JudgeTrust::Trusted;
            assert_eq!(html.contains(GOOD), green, "{d:?} {t:?}: {html}");
            assert!(
                html.contains("+0.12") || html.contains("-0.12"),
                "mean Δ shown"
            );
            assert!(
                html.contains("0.004") && html.contains("30"),
                "p and n shown"
            );
            if matches!(d, Direction::Better | Direction::Worse) && t != JudgeTrust::Trusted {
                assert!(html.contains("Lead:") && html.contains("dv-lead"), "{html}");
            }
        }
    }
    let moved = Comparable::Changed(vec!["judge: a → b".into()]);
    let html = verdict(&cmp(Direction::Better), &moved, JudgeTrust::Trusted, "/").into_string();
    assert!(html.contains("Not comparable") && !html.contains(GOOD) && !html.contains("better"));
}
