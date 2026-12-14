//! The A/A floor and the two scorers side by side, on the Lab #1 stub (track residue, R5).

use serde_json::{json, Value};

use super::command::gate_decision;
use super::tests_lab::{event_id, flips, traffic, Lab, AA_FLIP, OPUS};
use super::ReplayArgs;

fn f(v: &Value) -> f64 {
    v.as_f64().expect("a number")
}

/// `--aa`, then a replay: the A/A run records its own disagreement, and the replay that follows
/// prints that floor with the A/A run's id beside its delta.
#[test]
fn an_aa_replay_measures_the_floor_a_later_replay_reports() {
    let lab = Lab::start(traffic(OPUS), "2");
    let aa_endpoint = lab.endpoint("aa");
    let aa = lab.replay(ReplayArgs {
        aa: true,
        ..lab.args(&aa_endpoint)
    });
    let a = aa.block();
    let aa_id = aa.result.as_ref().unwrap().replay_id.clone();
    assert_eq!(a["aa"], true);
    // The served configuration disagreed with itself on one request of 36.
    assert_eq!(flips(a, "lost"), vec![event_id(AA_FLIP)]);
    assert_eq!(a["aa_floor"]["run_id"], json!(aa_id));
    assert_eq!(a["aa_floor"]["n"], 36);
    assert!((f(&a["aa_floor"]["disagreement"]) - 1.0 / 36.0).abs() < 1e-12);

    let candidate = lab.endpoint("sonnet");
    let later = lab.replay(lab.args(&candidate));
    let b = later.block();
    assert_eq!(b["aa"], false);
    assert_eq!(
        b["aa_floor"],
        json!({ "run_id": aa_id, "disagreement": 1.0 / 36.0, "n": 36 })
    );
    assert_ne!(later.result.as_ref().unwrap().replay_id, aa_id);
    assert_eq!(b["status"], "regressed");

    // A replay names a configuration unless it is the A/A, and an A/A keeps each request's own
    // system prompt.
    let no_candidate = lab.replay(ReplayArgs {
        candidate: None,
        ..lab.args("")
    });
    let err = no_candidate.result.unwrap_err().to_string();
    assert!(err.contains("--candidate is required"), "{err}");
    let prompted = lab.replay(ReplayArgs {
        aa: true,
        system_prompt: Some("be terse"),
        ..lab.args(&aa_endpoint)
    });
    let err = prompted.result.unwrap_err().to_string();
    assert!(err.contains("keeps its own system prompt"), "{err}");
}

/// Both scorers available: the outcome decides, the judge's reading rides beside it — and here it
/// shows exactly what it is for. This judge finds every answer plausible, so it sees no flip at
/// all while the outcomes show five.
#[test]
fn the_judge_reading_rides_beside_an_outcome_scored_verdict() {
    let lab = Lab::start(traffic(OPUS), "2");
    let candidate = lab.endpoint("sonnet");
    let ran = lab.replay(ReplayArgs {
        rubric: Some("rub-llm"),
        ..lab.args(&candidate)
    });
    let b = ran.block();
    assert_eq!(
        (&b["scored_by"], &b["status"]),
        (&json!("outcome_reference"), &json!("regressed"))
    );
    let also = &b["also"];
    assert_eq!(also["scored_by"], "judge");
    assert_eq!(also["judge"]["model"], "openai/judge-x");
    assert_eq!(also["judge"]["trust"], "unknown");
    assert_eq!(also["judge"]["calls"], 72);
    assert_eq!(*lab.world.judge_calls.lock().unwrap(), 72);
    assert_eq!(also["transitions"]["lost"], 0);
    assert_eq!(also["lost"], json!([]));
    assert_eq!(also["status"], "passed");
    // The verdict, its trust and its gate are the outcome's: the second reading never decides.
    let done = ran.result.as_ref().unwrap();
    assert_eq!(done.trust.as_deref(), Some("not_applicable"));
    assert_eq!(gate_decision(done).code, 3);
    // Only the verdict's scorer writes scores.
    assert!(lab
        .world
        .posted("/v1/scores")
        .iter()
        .all(|s| s["scored_by"] == "outcome:github-labels@v1"));

    // Asked for by name, the judge decides and the outcome reading is the one beside it.
    let judged = lab.replay(ReplayArgs {
        rubric: Some("rub-llm"),
        score_by: "judge",
        ..lab.args(&candidate)
    });
    let j = judged.block();
    assert_eq!(
        (&j["scored_by"], &j["status"]),
        (&json!("judge"), &json!("passed"))
    );
    assert_eq!(j["also"]["scored_by"], "outcome_reference");
    assert_eq!(j["also"]["policy"], "github-labels@v1");
    assert_eq!(j["also"]["status"], "regressed");
    assert_eq!(j["also"]["lost"].as_array().map(Vec::len), Some(5));
    assert_eq!(j["also"]["paired"]["source"], "outcome");
    // A pass from a judge nobody calibrated is a pass with a caveat, as the bench gate says it.
    let gate = gate_decision(judged.result.as_ref().unwrap());
    assert_eq!(gate.code, 0);
    assert!(gate
        .reason
        .is_some_and(|r| r.contains("never been calibrated")));
}
