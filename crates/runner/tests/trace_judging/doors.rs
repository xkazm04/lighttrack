//! What the command accepts and refuses, and that without a new flag nothing about it changed.

use serde_json::{json, Value};

use crate::world::{calls, run, runner, serve, world};

/// With no new flag, the same requests, bodies and lines as before the flags existed, except that a
/// verdict is posted when it arrives.
#[test]
fn without_a_flag_the_plain_cycle_is_unchanged() {
    let w = world(2);
    let (base, log) = serve(&w);
    let out = runner(&base, &["--jobs", "1"], &["--once"])
        .output()
        .expect("spawn");
    assert!(out.status.success());
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "  - trace trace-00 score=1.00/1 pass=true :: ok\n  \
         - trace trace-01 score=1.00/1 pass=true :: ok\n\
         cycle: scored 2, failed 0 (judge 0, post 0, fetch 0), set aside 0\n"
    );
    let log = log.lock().expect("log");
    let paths: Vec<String> = log
        .iter()
        .map(|r| format!("{} {}", r.method, r.path.split('?').next().unwrap_or("")))
        .collect();
    assert_eq!(
        paths,
        [
            "GET /v1/traces",
            "GET /v1/traces/trace-00",
            "GET /v1/traces/trace-01",
            "POST /v1/chat/completions",
            "POST /v1/traces/trace-00/score",
            "POST /v1/chat/completions",
            "POST /v1/traces/trace-01/score",
        ]
    );
    let body = log[4].body.as_object().expect("body");
    let keys: Vec<&str> = body.keys().map(String::as_str).collect();
    assert_eq!(
        keys,
        [
            "cost_usd",
            "detail",
            "max",
            "pass",
            "reasoning",
            "rubric",
            "rubric_id",
            "scored_by",
            "value"
        ]
    );
}

/// A server that cannot store screens is said once and ends the run, before anything is paid for.
#[test]
fn an_api_without_the_route_is_a_clear_error_and_not_a_loop() {
    let w = world(3);
    w.lock().expect("world").old_api = true;
    let (base, log) = serve(&w);
    for args in [
        &["--interval", "1", "--screen", "model:openai/screen-x"][..],
        &["--interval", "1", "--evidence", "trace"][..],
    ] {
        let (out, said) = run(&base, args);
        assert!(!out.status.success());
        assert!(said.contains("cannot store trace screens"), "{said}");
        assert!(said.contains("HTTP 404"), "{said}");
    }
    assert_eq!(log.lock().expect("log").len(), 2, "one request per run");
}

/// Paying again for every screen, every cycle, is what a silently ignored filter would do.
#[test]
fn an_api_that_ignores_the_trace_filter_is_an_error_and_not_a_second_bill() {
    let w = world(4);
    let (base, log) = serve(&w);
    let args = [
        "--once",
        "--screen",
        "model:openai/screen-x",
        "--budget",
        "1",
    ];
    run(&base, &args);
    w.lock().expect("world").ignores_trace_id = true;
    let before = log
        .lock()
        .expect("log")
        .iter()
        .filter(|r| r.method == "POST")
        .count();
    let (out, said) = run(&base, &args);
    assert!(!out.status.success());
    assert!(said.contains("does not filter by trace_id"), "{said}");
    let after = log
        .lock()
        .expect("log")
        .iter()
        .filter(|r| r.method == "POST")
        .count();
    assert_eq!(after, before, "{said}");
}

#[test]
fn a_plan_calls_no_model_and_stores_nothing() {
    let w = world(6);
    let (base, log) = serve(&w);
    for args in [
        &[
            "--plan",
            "--evidence",
            "trace",
            "--screen",
            "model:openai/screen-x",
            "--budget",
            "2",
        ][..],
        &["--plan"][..],
    ] {
        let (out, said) = run(&base, args);
        assert!(out.status.success(), "{said}");
        assert!(said.contains("judge: up to"), "{said}");
        assert!(
            said.contains("No model was called and nothing was stored"),
            "{said}"
        );
    }
    assert!(log.lock().expect("log").iter().all(|r| r.method == "GET"));
    let (_, said) = run(
        &base,
        &[
            "--plan",
            "--screen",
            "model:openai/screen-x",
            "--budget",
            "2",
        ],
    );
    assert!(
        said.contains("screen: up to 6 call(s) to openai/screen-x"),
        "{said}"
    );
    assert!(
        said.contains("judge: up to 2 call(s) to openai/judge-x"),
        "{said}"
    );
}

#[test]
fn the_dollar_ceiling_stops_new_calls_and_says_so() {
    let w = world(3);
    let (base, log) = serve(&w);
    // Each verdict costs $0.10: the second one reaches the ceiling.
    let out = runner(
        &base,
        &["--jobs", "1", "--max-cost", "0.15"],
        &[
            "--once",
            "--evidence",
            "trace",
            "--screen",
            "model:openai/screen-x",
        ],
    )
    .output()
    .expect("spawn");
    let said = String::from_utf8_lossy(&out.stdout);
    assert_eq!(calls(&log, "judge-x").len(), 2, "{said}");
    assert!(
        said.contains("PARTIAL: --max-cost was reached, 1 call(s) were not made"),
        "{said}"
    );
}

#[test]
fn the_queue_payload_carries_the_options_only_when_given() {
    let w = world(0);
    let (base, log) = serve(&w);
    run(&base, &["--via-queue"]);
    run(
        &base,
        &[
            "--via-queue",
            "--evidence",
            "trace",
            "--screen",
            "model:openai/screen-x",
            "--budget",
            "3",
        ],
    );
    let log = log.lock().expect("log");
    let sent: Vec<&Value> = log
        .iter()
        .filter(|r| r.path == "/v1/jobs")
        .map(|r| &r.body["payload"])
        .collect();
    assert_eq!(
        sent[0],
        &json!({ "project": "p", "rubric": "be right", "sample_every": 1, "errors_always": false,
            "settle_secs": 120, "limit": 100 })
    );
    assert_eq!(sent[1]["evidence"], "trace");
    assert_eq!(
        (&sent[1]["screen"], &sent[1]["budget"]),
        (&json!("model:openai/screen-x"), &json!(3))
    );
    assert!(sent[1].get("random_share").is_none());
}

#[test]
fn a_budget_without_a_screen_is_refused_before_any_request() {
    let (base, log) = serve(&world(1));
    for args in [
        &["--budget", "3"][..],
        &["--screen", "guess"][..],
        &["--screen", "rules"][..],
        &["--screen", "model:openai/screen-x", "--random-share", "2"][..],
    ] {
        assert!(!run(&base, args).0.status.success());
    }
    assert!(log.lock().expect("log").is_empty());
}
