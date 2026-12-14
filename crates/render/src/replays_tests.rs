use super::*;
use serde_json::json;

fn replay() -> Value {
    json!({
        "id": "run-c", "name": "triage", "status": "regressed",
        "served": { "run_id": "run-s", "mean_score": 0.9 },
        "candidate": { "run_id": "run-c", "mean_score": 0.7 },
        "replay": {
            "arm": "candidate", "pair_run": "run-s",
            "window": { "since": "2026-12-01T00:00:00.000000000Z", "until": null,
                        "name": "triage", "sampled": 10, "eligible": 12, "of": 20,
                        "ineligible": { "tools": 5, "multi_turn": 3 }, "scrubbed": 2,
                        "strategy": "recent" },
            "manifest_sha256": "0123456789abcdef0123456789abcdef",
            "served": { "targets": { "claude/opus": 10 }, "calls": 0 },
            "candidate": { "target": "claude/sonnet@low", "calls": 10,
                           "system_prompt_sha256": null, "cost_usd": 0.0123 },
            "scored_by": "judge", "policy": null,
            "judge": { "model": "openai/judge-x", "rubric_id": "rub", "trust": "untrusted",
                       "label_source": "outcome:github-labels@v1", "calls": 14, "reused": 4,
                       "identical": 2 },
            "paired": { "n": 10, "delta": -0.2, "z": -2.1, "p": 0.0357, "mcnemar_p": null },
            "transitions": { "stable_pass": 7, "stable_fail": 1, "lost": 2, "gained": 0,
                             "void": 0 },
            "flips": { "lost": [
                { "event_id": "ev-1", "also": ["ev-9"], "input_sha256": "x",
                  "served_score": 1.0, "candidate_score": 0.0,
                  "served_answer": "bug", "candidate_answer": "question" }], "gained": [] },
            "aa_floor": null, "status": "regressed",
            "claim": "fixed-set difference over the pinned cohort"
        }
    })
}

#[test]
fn the_detail_says_what_was_measured_and_what_was_not() {
    let md = detail(&replay()).expect("renders");
    for needle in [
        "`run-c`",
        "12 eligible of 20",
        "tools 5",
        "2 sampled input(s) were rewritten",
        "claude/opus ×10 · 0 generation call(s)",
        "each request's own",
        "trust: untrusted (labels: outcome:github-labels@v1)",
        "4 stored verdict(s) reused, 2 identical",
        "**Δ -20.0 pts** (candidate − served) over 10",
        "McNemar: not measured",
        "Scored by: judge",
        "A/A floor: not measured",
        "2 lost · 0 gained",
        "`ev-1` (+1 more with the same input)",
        "candidate: question",
        "fixed-set difference",
    ] {
        assert!(md.contains(needle), "missing '{needle}' in:\n{md}");
    }
    assert!(
        !md.contains("**Gained**"),
        "an empty flip list prints no heading"
    );
    assert!(detail(&json!({ "id": "x" })).is_none());
}

#[test]
fn a_measured_floor_and_an_untestable_delta_read_differently() {
    let mut v = replay();
    v["replay"]["aa_floor"] = json!({ "run_id": "aa-1", "disagreement": 0.05, "n": 40 });
    v["replay"]["paired"] = Value::Null;
    let md = detail(&v).unwrap();
    assert!(md.contains("A/A floor: 5.0% self-disagreement over 40 (run `aa-1`)"));
    assert!(md.contains("Δ not testable"));
}

#[test]
fn the_list_is_one_row_per_replay() {
    let page = json!({ "replays": [
        { "id": "run-c", "name": "triage", "candidate": "claude/sonnet@low", "n_cases": 10,
          "delta": -0.2, "p": 0.0357, "scored_by": "judge", "status": "regressed",
          "started_at": "2026-12-10T10:00:00.000000000Z",
          "transitions": { "lost": 2, "gained": 0 } },
        { "id": "run-d", "name": "triage", "candidate": "x", "n_cases": 1, "delta": null,
          "p": null, "scored_by": "judge", "status": "no_baseline",
          "started_at": "2026-12-11T10:00:00.000000000Z", "transitions": {} }
    ]});
    let md = list(&page).unwrap();
    assert!(md.contains("**2 replay(s)**"));
    assert!(md.contains("-20.0 pts") && md.contains("0.036") && md.contains("—"));
    assert_eq!(list(&json!({ "replays": [] })).unwrap(), "_No replays._");
}

/// An outcome-scored replay names its policy and no judge; the judge's reading, when there is
/// one, is printed beside the verdict and labelled as not deciding it.
#[test]
fn an_outcome_scored_replay_prints_the_other_reading_beside_the_verdict() {
    let mut v = replay();
    let b = &mut v["replay"];
    b["scored_by"] = json!("outcome_reference");
    b["policy"] = json!("github-labels@v1");
    b["judge"] = Value::Null;
    b["paired"] = json!({ "n": 36, "delta": -0.1389, "z": -2.376, "p": 0.0175,
                          "mcnemar_p": 0.0625, "source": "outcome" });
    b["also"] = json!({
        "scored_by": "judge", "policy": null,
        "judge": { "model": "openai/judge-x", "rubric_id": "rub", "trust": "unknown",
                   "calls": 72, "reused": 0, "identical": 0 },
        "paired": { "n": 36, "delta": 0.0, "z": 0.0, "p": 1.0, "mcnemar_p": 1.0 },
        "transitions": { "stable_pass": 36, "stable_fail": 0, "lost": 0, "gained": 0, "void": 0 },
        "lost": [], "gained": [], "status": "passed",
    });
    let md = detail(&v).expect("renders");
    for needle in [
        "Scored by: outcome_reference · policy `github-labels@v1`",
        "**Δ -13.9 pts** (candidate − served) over 36 paired request(s) · z -2.38",
        "anchored to outcomes",
        "McNemar p 0.0625",
        "**Also scored by judge**",
        "openai/judge-x under rubric `rub` · trust: unknown",
        "Δ +0.0 pts over 36",
        "0 lost · 0 gained",
        "would read: passed",
        "does not decide the status",
        "Only the outcome_reference reading lost: `ev-1`",
    ] {
        assert!(md.contains(needle), "missing '{needle}' in:\n{md}");
    }
    assert!(
        !md.contains("trust: untrusted"),
        "no judge scored the verdict"
    );
}

#[test]
fn an_aa_replay_and_a_partial_one_say_what_they_are() {
    let mut v = replay();
    v["replay"]["aa"] = json!(true);
    v["replay"]["aa_floor"] = json!({ "run_id": "run-c", "disagreement": 0.2, "n": 10 });
    let md = detail(&v).unwrap();
    assert!(
        md.contains("A/A: the served configuration against itself"),
        "{md}"
    );
    assert!(
        md.contains("A/A floor: 20.0% self-disagreement over 10 (this run)"),
        "{md}"
    );

    let mut p = replay();
    p["replay"]["status"] = json!("partial");
    let md = detail(&p).unwrap();
    assert!(
        md.contains("the cost ceiling stopped the candidate arm"),
        "{md}"
    );
}

/// A replay queued and not yet run has a job, not a block: its standing is the job's.
#[test]
fn a_queued_replay_prints_the_jobs_standing() {
    let v = json!({
        "id": "rid", "name": "triage", "status": "running", "pending": true, "replay": null,
        "job": { "id": "job-1", "status": "running", "progress": "replaying 'triage'",
                 "error": null },
    });
    let md = detail(&v).expect("renders");
    assert!(
        md.contains("**replay** `rid` · triage · queued as job `job-1` (running)"),
        "{md}"
    );
    assert!(
        md.contains("replaying 'triage'") && md.contains("no verdict yet"),
        "{md}"
    );
    let failed = json!({
        "id": "rid", "name": "all", "status": "failed", "pending": true, "replay": null,
        "job": { "id": "job-1", "status": "failed", "error": "no replayable events" },
    });
    assert!(detail(&failed)
        .unwrap()
        .contains("error: no replayable events"));
}
