//! `lt-runner replay` end to end, offline, against the stub world in `tests_world`: selection,
//! the candidate calls, verdict reuse, the fold, and what gets written.

use serde_json::{json, Value};

use super::tests_world::*;

#[test]
fn a_replay_scores_both_arms_and_records_two_runs_and_no_events() {
    let ran = replay(traffic(), vec![stored_e06()], "e2e");
    let done = ran.result.expect("replay");
    assert_eq!(
        (done.replay_id.as_str(), done.status.as_str()),
        ("rid", "passed")
    );
    let b = &ran.report["replay"];

    // Selection: seven of nine, each refusal counted under its name.
    assert_eq!(b["window"]["of"], 9);
    assert_eq!(b["window"]["eligible"], 7);
    assert_eq!(b["window"]["sampled"], 7);
    assert_eq!(
        b["window"]["ineligible"],
        json!({ "tools": 1, "redaction_hash": 1 })
    );
    assert_eq!(
        b["manifest"],
        json!(["e01", "e02", "e03", "e04", "e05", "e06", "e09"])
    );

    // The served arm generated nothing; the candidate was asked each request once, with the
    // request's own system prompt and no reference answer.
    assert_eq!(b["served"]["calls"], 0);
    assert_eq!(b["served"]["targets"], json!({ "claude/opus": 7 }));
    assert_eq!(b["candidate"]["calls"], 7);
    let asked = ran.world.candidate_calls.lock().unwrap().clone();
    assert_eq!(asked.len(), 7);
    for call in &asked {
        assert_eq!(call["system_prompt"], SYSTEM);
        assert!(call.get("expected").is_none_or(Value::is_null), "{call}");
    }
    assert!(b["candidate"]["system_prompt_sha256"].is_null());
    assert!((b["candidate"]["cost_usd"].as_f64().unwrap() - 0.012).abs() < 1e-9);

    // Scoring: e06's stored verdict is reused, e04's identical answer takes the served verdict,
    // e05 has no candidate answer. Eleven judge calls, and the stub saw exactly eleven.
    assert_eq!(b["scored_by"], "judge");
    let j = &b["judge"];
    assert_eq!(
        (
            j["calls"].as_u64(),
            j["reused"].as_u64(),
            j["identical"].as_u64()
        ),
        (Some(11), Some(1), Some(1))
    );
    assert_eq!(*ran.world.judge_calls.lock().unwrap(), 11);
    assert_eq!(j["model"], "openai/judge-x");
    assert_eq!(j["trust"], "untrusted");
    assert_eq!(j["label_source"], "outcome:github-labels@v1");

    // The fold.
    assert_eq!(
        b["transitions"],
        json!({ "stable_pass": 2, "stable_fail": 1, "lost": 2, "gained": 1, "void": 1 })
    );
    let ids = |k: &str| -> Vec<&str> {
        b["flips"][k]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| f["event_id"].as_str().unwrap())
            .collect()
    };
    assert_eq!(ids("lost"), ["e02", "e06"]);
    assert_eq!(ids("gained"), ["e03"]);
    assert_eq!(b["flips"]["lost"][0]["served_answer"], "RIGHT: lose b");
    assert_eq!(
        b["flips"]["lost"][0]["candidate_answer"],
        "ZZFAIL again: lose b"
    );
    assert_eq!(b["paired"]["n"], 6);
    assert!((b["paired"]["delta"].as_f64().unwrap() + 1.0 / 6.0).abs() < 1e-9);
    // Two lost against one gained is no evidence on its own: 2·(C(3,0)+C(3,1))/2³, capped at 1.
    assert_eq!(b["paired"]["mcnemar_p"], 1.0);
    // No outcome policy and no A/A replay: named as absent, never as a zero.
    assert!(b["policy"].is_null() && b["aa_floor"].is_null() && b.get("also").is_none());
    assert!(b["claim"]
        .as_str()
        .unwrap()
        .contains("fixed-set difference"));

    // The write set: one registration, the verdicts, two runs — and not one event.
    let reg = ran.world.posted("/v1/replays");
    assert_eq!(reg.len(), 1);
    assert_eq!(
        (reg[0]["name"].as_str(), reg[0]["mode"].as_str()),
        (Some("triage"), Some("caller"))
    );
    let scores = ran.world.posted("/v1/scores");
    let (served, cand): (Vec<&Value>, Vec<&Value>) =
        scores.iter().partition(|s| s["run_id"] == "sid");
    assert_eq!((served.len(), cand.len()), (6, 6));
    assert!(served
        .iter()
        .all(|s| s["event_id"].is_string() && s["kind"] == "rubric"));
    assert!(
        !served.iter().any(|s| s["event_id"] == "e06"),
        "a reused verdict is not rewritten"
    );
    for s in &cand {
        assert_eq!(s["run_id"], "rid");
        assert!(
            s.get("event_id").is_none(),
            "a candidate verdict names no event: {s}"
        );
        assert!(s["detail"]["candidate"]["text"].is_string());
        assert_eq!(s["scored_by"], "openai/judge-x");
    }
    let runs = ran.world.posted("/v1/benchmark-runs");
    assert_eq!(runs.len(), 2);
    assert_eq!(
        (runs[0]["id"].as_str(), runs[0]["status"].as_str()),
        (Some("sid"), Some("completed"))
    );
    assert_eq!(
        runs[0]["report"]["target_kind"],
        json!({ "type": "served" })
    );
    assert_eq!(runs[0]["report"]["replay"]["arm"], "served");
    assert_eq!(runs[0]["report"]["replay"]["pair_run"], "rid");
    assert_eq!(
        (runs[1]["id"].as_str(), runs[1]["status"].as_str()),
        (Some("rid"), Some("passed"))
    );
    assert_eq!(runs[1]["report"]["replay"]["arm"], "candidate");
    assert_eq!(runs[1]["report"]["replay"]["pair_run"], "sid");
    assert_eq!(
        runs[1]["report"]["replay"]["manifest_sha256"],
        b["manifest_sha256"]
    );
    assert_eq!(runs[1]["report"]["cases"].as_array().unwrap().len(), 6);
    assert_eq!(runs[0]["report"]["cases"].as_array().unwrap().len(), 7);
    assert_eq!(runs[1]["benchmark_id"], "bid");

    // No pollution: the event store holds what it held, and nothing was posted anywhere else.
    assert_eq!(ran.world.events.lock().unwrap().len(), 9);
    let posts = ran.world.posts.lock().unwrap();
    let doors: std::collections::BTreeSet<&str> = posts.iter().map(|(p, _)| p.as_str()).collect();
    assert_eq!(
        doors.into_iter().collect::<Vec<_>>(),
        ["/v1/benchmark-runs", "/v1/replays", "/v1/scores"]
    );
}

/// The cohort is a set: the order events arrive in changes nothing, and dropping one changes the
/// manifest hash.
#[test]
fn shuffling_changes_nothing_and_dropping_an_event_changes_the_manifest() {
    let base = replay(traffic(), vec![], "base").report;
    let mut shuffled = traffic();
    shuffled.reverse();
    shuffled.swap(0, 4);
    let again = replay(shuffled, vec![], "shuffled").report;
    // Two things legitimately differ between two runs and neither is the cohort: each stub
    // listens on its own port (the candidate's url), and `7d` is resolved against the clock.
    let comparable = |report: &Value| {
        let mut block = report["replay"].clone();
        block["candidate"]["target"] = Value::Null;
        block["window"]["since"] = Value::Null;
        block
    };
    assert_eq!(comparable(&again), comparable(&base));
    assert_eq!(
        again["replay"]["manifest_sha256"],
        base["replay"]["manifest_sha256"]
    );
    assert_eq!(
        again["candidate"]["mean_score"],
        base["candidate"]["mean_score"]
    );

    let mut fewer = traffic();
    fewer.retain(|e| e["id"] != "e03");
    let dropped = replay(fewer, vec![], "dropped").report;
    assert_ne!(
        dropped["replay"]["manifest_sha256"],
        base["replay"]["manifest_sha256"]
    );
    assert_eq!(dropped["replay"]["window"]["sampled"], 6);
    assert_eq!(dropped["replay"]["transitions"]["gained"], 0);
}

/// A project whose payloads are hashed has nothing to replay, and the command fails saying so —
/// before it registers, generates or records anything.
#[test]
fn a_hash_redacted_project_fails_with_the_reason_named() {
    let events: Vec<Value> = (0..4)
        .map(|i| {
            ev(
                &format!("h{i}"),
                "q",
                "a",
                json!({ "metadata": { "redaction": { "policy": "hash" } } }),
            )
        })
        .collect();
    let ran = replay(events, vec![], "hash");
    let err = ran
        .result
        .expect_err("nothing to replay is an error, never an empty pass");
    let msg = format!("{err:#}");
    assert!(msg.contains("0 eligible of 4"), "{msg}");
    assert!(msg.contains("project redaction is hash"), "{msg}");
    assert!(ran.world.posts.lock().unwrap().is_empty());
    assert!(ran.world.candidate_calls.lock().unwrap().is_empty());
    assert_eq!(*ran.world.judge_calls.lock().unwrap(), 0);
    assert!(ran.report.is_null());
}
