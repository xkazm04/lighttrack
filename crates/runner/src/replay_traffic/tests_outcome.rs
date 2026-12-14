//! Outcome-scored replay, end to end on the loopback stub (track residue, R5).
//!
//! The headline is Lab #1: 36 issues `claude/opus@low` triaged in production, replayed against
//! `claude/sonnet@low`, both arms scored against the labels the maintainers actually applied. No
//! judge is called anywhere in it.

use serde_json::{json, Value};

use super::command::gate_decision;
use super::tests_lab::{flips, lost_events, traffic, Lab, OPUS, SONNET};
use super::ReplayArgs;

fn f(v: &Value) -> f64 {
    v.as_f64().expect("a number")
}

#[test]
fn lab_one_replaying_opus_traffic_against_sonnet_regresses_by_outcomes() {
    let lab = Lab::start(traffic(OPUS), "2");
    let candidate = lab.endpoint("sonnet");
    let ran = lab.replay(lab.args(&candidate));
    let b = ran.block();

    // Scored by what the maintainers did; no judge, and no judge block claiming one.
    assert_eq!(b["scored_by"], "outcome_reference");
    assert_eq!(b["policy"], "github-labels@v1");
    assert!(b["judge"].is_null() && b.get("also").is_none());
    assert_eq!(*lab.world.judge_calls.lock().unwrap(), 0);

    // The cohort: all 36, the served arm read back, the candidate asked each once.
    assert_eq!(b["window"]["sampled"], 36);
    assert_eq!(b["served"]["calls"], 0);
    assert_eq!(b["served"]["targets"], json!({ "claude/opus": 36 }));
    assert_eq!(b["candidate"]["calls"], 36);
    assert_eq!(*lab.world.candidate_calls.lock().unwrap(), 36);

    // −13.9 points: opus matched the labels on 29 of 36, sonnet on 24.
    assert_eq!(ran.report["served"]["pass_rate"], json!(29.0 / 36.0));
    assert_eq!(ran.report["candidate"]["pass_rate"], json!(24.0 / 36.0));
    let p = &b["paired"];
    assert_eq!(
        (p["n"].as_u64(), p["source"].as_str()),
        (Some(36), Some("outcome"))
    );
    assert!((f(&p["delta"]) + 5.0 / 36.0).abs() < 1e-12);
    assert_eq!(format!("{:.1}", f(&p["delta"]) * 100.0), "-13.9");
    assert_eq!(format!("{:.2}", f(&p["z"])), "-2.38");
    assert!(f(&p["p"]) > 0.017 && f(&p["p"]) < 0.018, "{}", p["p"]);
    // Five lost, none gained: 2·(½)⁵.
    assert_eq!(p["mcnemar_p"], 0.0625);
    assert_eq!(
        b["transitions"],
        json!({ "stable_pass": 24, "stable_fail": 7, "lost": 5, "gained": 0, "void": 0 })
    );
    assert_eq!(flips(b, "lost"), lost_events());
    assert!(flips(b, "gained").is_empty());
    // Both answers are readable on a flip.
    let flip = &b["flips"]["lost"][0];
    for arm in ["served_answer", "candidate_answer"] {
        assert!(
            flip[arm].as_str().is_some_and(|a| a.contains("\"kind\"")),
            "{arm}"
        );
    }

    // `regressed`, and under `--gate` that is exit 3: there is no judge whose trust could soften
    // it.
    assert_eq!(b["status"], "regressed");
    let done = ran.result.as_ref().expect("replay");
    assert_eq!(done.trust.as_deref(), Some("not_applicable"));
    let gate = gate_decision(done);
    assert_eq!((gate.code, gate.reason), (3, None));
    // Nobody ran an A/A on this traffic: not measured, which is not zero.
    assert!(b["aa_floor"].is_null() && b["aa"] == false);

    // What was written: two runs, 36 candidate verdicts that name no event, and no event at all.
    // A served verdict is an outcome — ground truth — and is never written as a score.
    assert!(lab.world.posted("/v1/events").is_empty());
    assert_eq!(lab.world.events.lock().unwrap().len(), 36);
    let scores = lab.world.posted("/v1/scores");
    assert_eq!(scores.len(), 36);
    for s in &scores {
        assert!(s.get("event_id").is_none(), "{s}");
        assert_eq!(s["kind"], "compare_cell");
        assert_eq!(s["scored_by"], "outcome:github-labels@v1");
        assert_eq!(s["run_id"], "rid-1");
    }
    let runs = lab.world.posted("/v1/benchmark-runs");
    assert_eq!(runs.len(), 2);
    assert_eq!(
        (&runs[0]["id"], &runs[0]["status"]),
        (&json!("sid-1"), &json!("completed"))
    );
    assert_eq!(
        (&runs[1]["id"], &runs[1]["status"]),
        (&json!("rid-1"), &json!("regressed"))
    );
    assert!(runs[1]["report"]["judge_model"].is_null());
    assert_eq!(runs[1]["report"]["cases"][0]["verdict"], "reference");
    assert_eq!(runs[0]["report"]["cases"][0]["verdict"], "outcome");
}

/// Exchange the arms — sonnet's answers as the traffic, opus as the candidate — and the same five
/// requests are gained instead of lost, the delta changes sign, and nothing regressed.
#[test]
fn swapping_the_arms_negates_the_outcome_scored_delta() {
    let forward = {
        let lab = Lab::start(traffic(OPUS), "2");
        let c = lab.endpoint("sonnet");
        lab.replay(lab.args(&c)).block().clone()
    };
    let lab = Lab::start(traffic(SONNET), "2");
    let c = lab.endpoint("opus");
    let ran = lab.replay(lab.args(&c));
    let back = ran.block();
    assert!((f(&forward["paired"]["delta"]) + f(&back["paired"]["delta"])).abs() < 1e-12);
    assert!((f(&forward["paired"]["z"]) + f(&back["paired"]["z"])).abs() < 1e-9);
    assert_eq!(forward["paired"]["p"], back["paired"]["p"]);
    assert_eq!(forward["paired"]["mcnemar_p"], back["paired"]["mcnemar_p"]);
    assert_eq!(flips(back, "gained"), lost_events());
    assert!(flips(back, "lost").is_empty());
    assert_eq!(forward["manifest_sha256"], back["manifest_sha256"]);
    assert_eq!(back["status"], "passed");
    assert_eq!(gate_decision(ran.result.as_ref().unwrap()).code, 0);
}

/// The cohort is a set: the order the events arrive in changes nothing, and losing one of them is
/// a different cohort with a different identity.
#[test]
fn shuffling_changes_nothing_and_dropping_an_event_changes_the_manifest() {
    let run = |events: Vec<Value>| {
        let lab = Lab::start(events, "2");
        let c = lab.endpoint("sonnet");
        lab.replay(lab.args(&c)).block().clone()
    };
    let straight = run(traffic(OPUS));
    let mut shuffled = traffic(OPUS);
    shuffled.reverse();
    shuffled.swap(3, 17);
    let shuffled = run(shuffled);
    for key in [
        "manifest_sha256",
        "manifest",
        "paired",
        "transitions",
        "status",
    ] {
        assert_eq!(straight[key], shuffled[key], "{key}");
    }
    assert_eq!(flips(&straight, "lost"), flips(&shuffled, "lost"));

    let mut fewer = traffic(OPUS);
    fewer.remove(9);
    let fewer = run(fewer);
    assert_eq!(fewer["window"]["sampled"], 35);
    assert_ne!(straight["manifest_sha256"], fewer["manifest_sha256"]);
}

/// Outcomes cover only part of the traffic: `auto` will not pass a verdict over the part someone
/// happened to act on as the cohort's, and says what would; asked for by name, the outcome scorer
/// scores what it covers and counts the rest as void.
#[test]
fn partial_outcome_coverage_is_refused_by_auto_and_void_by_name() {
    let lab = Lab::start(traffic(OPUS), "2");
    {
        let mut outcomes = lab.world.outcomes.lock().unwrap();
        let keep: Vec<String> = outcomes.keys().take(30).cloned().collect();
        outcomes.retain(|k, _| keep.contains(k));
    }
    let candidate = lab.endpoint("sonnet");
    let auto = lab.replay(lab.args(&candidate));
    let err = auto.result.unwrap_err().to_string();
    assert!(err.contains("settles 30 of the 36"), "{err}");
    // Refused before the candidate was asked anything, and before anything was recorded.
    assert_eq!(*lab.world.candidate_calls.lock().unwrap(), 0);
    assert!(lab.world.posts.lock().unwrap().is_empty());

    let named = lab.replay(ReplayArgs {
        score_by: "outcome",
        ..lab.args(&candidate)
    });
    let b = named.block();
    assert_eq!(b["scored_by"], "outcome_reference");
    assert_eq!(b["transitions"]["void"], 6);
    assert_eq!(b["paired"]["n"], 30);

    let missing = lab.replay(ReplayArgs {
        policy: Some("nope"),
        ..lab.args(&candidate)
    });
    let err = missing.result.unwrap_err().to_string();
    assert!(err.contains("no outcome policy 'nope'"), "{err}");
}

/// The ceiling bounds what the candidate arm spends: at $0.002 a call, one cent buys five. The
/// rest are not asked, and the replay is `partial` — unverified under a gate, never a pass.
#[test]
fn the_cost_ceiling_stops_the_candidate_arm_and_the_replay_is_partial() {
    let lab = Lab::start(traffic(OPUS), "1");
    let candidate = lab.endpoint("sonnet");
    let ran = lab.replay(ReplayArgs {
        max_cost: 0.01,
        ..lab.args(&candidate)
    });
    let b = ran.block();
    assert_eq!(b["status"], "partial");
    assert_eq!(b["candidate"]["calls"], 5);
    assert_eq!(*lab.world.candidate_calls.lock().unwrap(), 5);
    assert!((f(&b["candidate"]["cost_usd"]) - 0.01).abs() < 1e-9);
    assert_eq!(b["transitions"]["void"], 31);
    assert_eq!(gate_decision(ran.result.as_ref().unwrap()).code, 4);
}

/// A `replay_run` job is the command line as data: the worker records under the ids the API
/// minted at enqueue, lowers its ceiling to the job's, and reports what `--gate` would exit with.
#[test]
fn a_replay_run_job_records_under_its_registration_and_reports_the_gate() {
    let lab = Lab::start(traffic(OPUS), "2");
    let out = lab
        .job(json!({
            "project": "p", "since": "7d", "name": "issue-triage",
            "candidate": lab.endpoint("sonnet"), "max_cost_usd": 5.0,
            "replay_id": "queued-rid", "served_run_id": "queued-sid", "benchmark_id": "bid",
        }))
        .expect("the job runs");
    assert_eq!(out["kind"], "replay_run");
    assert_eq!(out["replay_id"], "queued-rid");
    assert_eq!(out["replay_path"], "/v1/replays/queued-rid?project=p");
    assert_eq!(
        (&out["status"], &out["scored_by"]),
        (&json!("regressed"), &json!("outcome_reference"))
    );
    assert_eq!(out["gate_exit_code"], 3);
    assert_eq!(out["max_cost_usd"], 5.0);
    let runs = lab.world.posted("/v1/benchmark-runs");
    assert_eq!(runs[0]["id"], "queued-sid");
    assert_eq!(runs[1]["id"], "queued-rid");

    // A payload that could only fail is refused before a single event is read.
    let err = lab
        .job(json!({ "project": "p", "since": "7d" }))
        .unwrap_err()
        .to_string();
    assert!(err.contains("'candidate' is required"), "{err}");
}
