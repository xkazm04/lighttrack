//! What a screened cycle reads, admits, judges and stores.

use std::process::Stdio;
use std::time::{Duration, Instant};

use serde_json::json;

use crate::world::{calls, event, posts, run, runner, serve, world, Shared};

#[test]
fn a_screen_and_a_budget_judge_whole_traces_and_never_more_than_asked() {
    let w = world(12);
    let (base, log) = serve(&w);
    let args = [
        "--once",
        "--evidence",
        "trace",
        "--screen",
        "model:openai/screen-x",
        "--budget",
        "5",
        "--errors-always",
    ];
    let (out, said) = run(&base, &args);
    assert!(out.status.success(), "{said}");
    let judged = calls(&log, "judge-x");
    assert_eq!(judged.len(), 5, "{said}");
    // The judge read every step of the run, each message once.
    let prompt = judged[0].body["messages"].to_string();
    let n = (0..12)
        .find(|i| prompt.contains(&format!("ask-{i:02}")))
        .expect("a trace");
    for word in ["ask", "look", "row", "done"] {
        assert_eq!(
            prompt.matches(&format!("{word}-{n:02}")).count(),
            1,
            "{word}: {prompt}"
        );
    }
    {
        let w = w.lock().expect("world");
        assert_eq!(w.screens.len(), 11, "the model answered trace-03 in prose");
        assert_eq!(w.scores.len(), 5, "a screen is never a score");
        for (id, s) in &w.scores {
            assert_eq!(s[0]["evidence"], "trace");
            let screen = w
                .screens
                .iter()
                .find(|x| x["trace_id"] == **id)
                .expect("screen");
            assert!(screen["admitted_by"].is_string(), "{screen}");
        }
        let admitted = w.screens.iter().filter(|s| s.get("admitted_by").is_some());
        assert_eq!(admitted.count(), 5);
        let failed = w
            .screens
            .iter()
            .find(|s| s["trace_id"] == "trace-00")
            .expect("screen");
        assert_eq!(failed["signals"][0], "error_span");
        assert_eq!(failed["screener"], "model:openai/screen-x/1");
    }
    assert!(said.contains("admitted 5 of at most 5: 1 random"), "{said}");
    assert!(said.contains("judge: spent $0.5000 (5 calls"), "{said}");

    // Next cycle: nothing is screened twice, the judged ones are skipped, the budget holds again.
    let (_, said) = run(&base, &args);
    assert!(said.contains("0 looked at, 6 already screened"), "{said}");
    assert_eq!(calls(&log, "judge-x").len(), 10);
    assert_eq!(w.lock().expect("world").scores.len(), 10);
}

#[test]
fn a_model_screen_ranks_and_one_failed_call_does_not_lose_the_cycle() {
    let w = world(12);
    let (base, log) = serve(&w);
    let args = [
        "--once",
        "--evidence",
        "trace",
        "--screen",
        "model:openai/screen-x",
        "--budget",
        "4",
        "--random-share",
        "0",
    ];
    let (out, said) = run(&base, &args);
    assert!(out.status.success(), "{said}");
    // Twelve traces, and the one that answered in prose was asked once more.
    assert_eq!(calls(&log, "screen-x").len(), 13);
    assert!(
        said.contains("11 looked at, 0 already screened, 1 failed"),
        "{said}"
    );
    // Each was stored when it was paid for, then all of them once more with who was admitted: a run
    // stopped at the last call must not have to buy the first ones again.
    assert_eq!(posts(&log, "/v1/trace-screens"), 11 + 1);
    let judged =
        |w: &Shared| -> Vec<String> { w.lock().expect("world").scores.keys().cloned().collect() };
    assert_eq!(judged(&w), ["trace-08", "trace-09", "trace-10", "trace-11"]);
    {
        let w = w.lock().expect("world");
        assert_eq!(w.screens.len(), 11);
        assert!(w.screens.iter().all(|s| s["trace_id"] != "trace-03"));
        assert_eq!(w.screens[0]["screener"], "model:openai/screen-x/1");
        assert!((w.screens[0]["cost_usd"].as_f64().expect("cost") - 0.001).abs() < 1e-9);
    }
    // Only the failed one is asked again; what is stored is read back.
    let (_, said) = run(&base, &args);
    assert_eq!(calls(&log, "screen-x").len(), 15, "{said}");
    assert_eq!(judged(&w).len(), 8);
}

#[test]
fn a_changed_trace_is_screened_and_judged_again() {
    let w = world(1);
    let (base, _log) = serve(&w);
    let args = [
        "--once",
        "--evidence",
        "trace",
        "--screen",
        "model:openai/screen-x",
    ];
    run(&base, &args);
    {
        let mut w = w.lock().expect("world");
        let more = event("trace-00", 2, json!({ "input": "later", "output": "more" }));
        w.traces.get_mut("trace-00").expect("trace").push(more);
        // What the API says once the digest no longer matches.
        w.scores.get_mut("trace-00").expect("score")[0]["stale"] = json!({ "reason": "changed" });
    }
    run(&base, &args);
    let w = w.lock().expect("world");
    assert_eq!((w.scores["trace-00"].len(), w.screens.len()), (2, 2));
}

#[test]
fn interval_keeps_cycling_and_screens_only_what_is_new() {
    let w = world(4);
    let (base, log) = serve(&w);
    let args = [
        "--interval",
        "1",
        "--evidence",
        "trace",
        "--screen",
        "model:openai/screen-x",
        "--budget",
        "1",
    ];
    let mut child = runner(&base, &[], &args)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn");
    let deadline = Instant::now() + Duration::from_secs(60);
    while posts(&log, "/score") < 3 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    let _ = child.kill();
    let _ = child.wait();
    // One verdict per cycle, and by then three cycles' worth without a trace judged twice.
    let w = w.lock().expect("world");
    assert!(w.scores.len() >= 3, "{:?}", w.scores.keys());
    assert!(w.scores.values().all(|s| s.len() == 1));
    let clean = |i: usize| {
        let asked = calls(&log, "screen-x");
        asked
            .iter()
            .filter(|r| {
                r.body["messages"]
                    .to_string()
                    .contains(&format!("ask-{i:02}"))
            })
            .count()
    };
    for i in 0..3 {
        assert_eq!(clean(i), 1, "trace {i} was screened again");
    }
}

#[test]
fn traces_that_stored_no_text_are_counted_and_not_judged() {
    let w = world(0);
    for i in 0..3 {
        let id = format!("bare-{i}");
        let bare = vec![event(&id, 0, json!({}))];
        w.lock().expect("world").traces.insert(id, bare);
    }
    let (base, log) = serve(&w);
    let (out, said) = run(&base, &["--once", "--evidence", "trace"]);
    assert!(out.status.success(), "{said}");
    assert!(
        said.contains("3 read, 3 with no stored text to read"),
        "{said}"
    );
    assert!(
        said.contains("none of these traces stored any text"),
        "{said}"
    );
    assert!(calls(&log, "judge-x").is_empty());
}

#[test]
fn a_verdict_is_stored_before_the_next_ones_are_paid_for() {
    let w = world(6);
    let (base, log) = serve(&w);
    let out = runner(&base, &["--jobs", "1"], &["--once", "--evidence", "trace"])
        .output()
        .expect("spawn lt-runner");
    assert!(out.status.success(), "{out:?}");
    // One worker, so a judge call follows the post of the verdict before it. Posting after the last
    // call lost every paid verdict when the cycle was stopped.
    let log = log.lock().expect("log");
    let paid: Vec<bool> = log
        .iter()
        .filter_map(|r| match r.body["model"] == "judge-x" {
            true => Some(true),
            false => (r.method == "POST" && r.path.ends_with("/score")).then_some(false),
        })
        .collect();
    assert_eq!(paid, [true, false].repeat(6));
}
