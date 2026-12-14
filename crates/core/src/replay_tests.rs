use super::*;

#[test]
fn transitions_classify_every_pair_of_verdicts() {
    assert_eq!(
        Transition::of(Some(true), Some(true)),
        Transition::StablePass
    );
    assert_eq!(
        Transition::of(Some(false), Some(false)),
        Transition::StableFail
    );
    assert_eq!(Transition::of(Some(true), Some(false)), Transition::Lost);
    assert_eq!(Transition::of(Some(false), Some(true)), Transition::Gained);
    assert_eq!(Transition::of(None, Some(true)), Transition::Void);
    assert_eq!(Transition::of(Some(true), None), Transition::Void);
    assert_eq!(
        serde_json::to_value(Transition::StablePass).unwrap(),
        serde_json::json!("stable_pass")
    );
}

/// The fields that do not apply are `null` on the wire — present, and not a zero that would read
/// as a measurement.
#[test]
fn unmeasured_fields_serialize_as_null_not_zero_and_not_absent() {
    let block = ReplayBlock {
        arm: ReplayArm::Candidate,
        pair_run: "served-run".into(),
        window: ReplayWindow::default(),
        manifest_sha256: "abc".into(),
        manifest: vec![],
        served: ReplayServed::default(),
        candidate: ReplayCandidate::default(),
        scored_by: SCORED_BY_JUDGE.into(),
        policy: None,
        judge: None,
        paired: Some(ReplayPaired::default()),
        transitions: Transitions::default(),
        flips: ReplayFlips::default(),
        aa_floor: None,
        aa: false,
        also: None,
        status: "passed".into(),
        claim: REPLAY_CLAIM.into(),
    };
    let v = serde_json::to_value(&block).unwrap();
    for key in ["policy", "aa_floor"] {
        assert!(
            v.get(key).is_some_and(|x| x.is_null()),
            "{key} must be null"
        );
    }
    assert!(v["paired"]["mcnemar_p"].is_null());
    // Absent rather than null: a judge-scored block has no second scorer and no anchor to name.
    assert!(v.get("also").is_none() && v["paired"].get("source").is_none());
    assert_eq!(v["aa"], false);
    assert_eq!(v["arm"], "candidate");
    assert_eq!(v["served"]["calls"], 0);

    let report = serde_json::json!({ REPLAY_KEY: v });
    let back = ReplayBlock::from_report(&report).expect("the block round-trips");
    assert_eq!(back, block);
    let served = back.for_arm(ReplayArm::Served, "candidate-run");
    assert_eq!(served.arm, ReplayArm::Served);
    assert_eq!(served.pair_run, "candidate-run");
    assert!(ReplayBlock::from_report(&serde_json::json!({})).is_none());
}

#[test]
fn the_replay_key_is_reserved_on_a_benchmark_target() {
    assert!(crate::RESERVED_TARGET_KEYS.contains(&REPLAY_KEY));
    let t = serde_json::json!({ "replay": { "name": "x" } });
    assert_eq!(crate::reserved_target_keys_in(&t), vec![REPLAY_KEY]);
}

/// A floor is the share of verdicts that flipped among the requests both arms have one for; with
/// none, there is no floor — which is not a floor of zero.
#[test]
fn an_aa_floor_is_flips_over_paired_requests_or_nothing() {
    let t = Transitions {
        stable_pass: 30,
        stable_fail: 4,
        lost: 1,
        gained: 1,
        void: 4,
    };
    let floor = AaFloor::measured("aa-run", &t).expect("36 paired requests");
    assert_eq!((floor.run_id.as_str(), floor.n), ("aa-run", 36));
    assert!((floor.disagreement - 2.0 / 36.0).abs() < 1e-12);
    let all_void = Transitions {
        void: 3,
        ..Transitions::default()
    };
    assert!(AaFloor::measured("aa-run", &all_void).is_none());
    // Perfect agreement is a measurement, and it is zero.
    let quiet = Transitions {
        stable_pass: 5,
        ..Transitions::default()
    };
    assert_eq!(
        AaFloor::measured("r", &quiet).map(|f| f.disagreement),
        Some(0.0)
    );
}

/// A block written before the outcome-scored fields existed still reads.
#[test]
fn a_block_without_the_newer_fields_still_parses() {
    let v = serde_json::json!({
        "arm": "candidate", "pair_run": "s", "window": { "since": "x", "until": null,
            "name": null, "sampled": 0, "eligible": 0, "of": 0, "ineligible": {} },
        "manifest_sha256": "abc", "served": { "targets": {}, "calls": 0 },
        "candidate": { "target": "t", "calls": 0, "system_prompt_sha256": null, "cost_usd": 0.0 },
        "scored_by": "judge", "policy": null, "judge": null,
        "paired": { "n": 2, "delta": 0.0, "z": 0.0, "p": 1.0, "mcnemar_p": null },
        "transitions": { "stable_pass": 0, "stable_fail": 0, "lost": 0, "gained": 0, "void": 0 },
        "flips": { "lost": [], "gained": [] }, "aa_floor": null,
        "status": "passed", "claim": "c",
    });
    let block: ReplayBlock = serde_json::from_value(v).expect("an R4 block");
    assert!(!block.aa && block.also.is_none());
    assert_eq!(block.paired.and_then(|p| p.source), None);
}
