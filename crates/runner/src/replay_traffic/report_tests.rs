use super::*;
use crate::replay_traffic::candidate_arm::NOT_ASKED;
use crate::replay_traffic::score::{Scored, Source};
use crate::replay_traffic::select::Replayable;
use lighttrack_core::stats::AnchorSource;
use lighttrack_core::time::Timestamp;
use lighttrack_core::{ArmVerdict, ScoreDetail};

fn arm(score: f64) -> Option<Scored> {
    Some(Scored {
        verdict: ArmVerdict {
            score,
            pass: score >= 0.7,
        },
        source: Source::Judged,
        reasoning: String::new(),
        detail: ScoreDetail::default(),
        cost_usd: None,
    })
}

fn fixture() -> (
    Vec<Replayable>,
    Vec<Result<Generated, String>>,
    Vec<CaseScores>,
) {
    // Five requests the candidate does clearly worse on and one it wins: a significant drop.
    let rows = [
        (1.0, 0.2),
        (1.0, 0.3),
        (0.9, 0.1),
        (0.3, 0.8),
        (1.0, 0.4),
        (0.9, 0.2),
    ];
    let mut sampled = Vec::new();
    let mut candidates = Vec::new();
    let mut scores = Vec::new();
    for (i, (s, c)) in rows.iter().enumerate() {
        sampled.push(Replayable {
            event_id: format!("e{i}"),
            trace_id: None,
            ts: Timestamp::now(),
            system: None,
            user: format!("q{i}"),
            served_output: format!("served {i}"),
            served_target: "claude/opus".into(),
            scrubbed: i == 0,
        });
        candidates.push(Ok(Generated {
            answer: format!("candidate {i}"),
            cost_usd: 0.01,
            latency_ms: None,
            tokens: 0,
        }));
        scores.push(CaseScores {
            served: arm(*s),
            candidate: arm(*c),
            errors: vec![],
        });
    }
    (sampled, candidates, scores)
}

/// What a test varies; everything else is the fixture's.
#[derive(Clone)]
struct Vary {
    scorer: Scorer,
    aa: bool,
    aa_floor: Option<AaFloor>,
    halted: bool,
    store_answers: bool,
    candidates: Option<Vec<Result<Generated, String>>>,
}

impl Default for Vary {
    fn default() -> Self {
        Vary {
            scorer: Scorer::Judge,
            aa: false,
            aa_floor: None,
            halted: false,
            store_answers: true,
            candidates: None,
        }
    }
}

fn built_with(scores: &[CaseScores], v: Vary) -> Built {
    let (sampled, candidates, _) = fixture();
    let candidates = v.candidates.unwrap_or(candidates);
    let candidate = Candidate::parse("claude/sonnet@low", None).unwrap();
    build(Inputs {
        window: ReplayWindow::default(),
        cohort: Cohort {
            sampled: &sampled[..scores.len()],
            candidates: &candidates[..scores.len()],
        },
        scores,
        candidate: &candidate,
        scorer: v.scorer,
        policy: None,
        judge: None,
        also: None,
        replay_id: "rid",
        served_run_id: "sid",
        aa: v.aa,
        aa_floor: v.aa_floor,
        halted: v.halted,
        store_answers: v.store_answers,
    })
}

fn built(scores: &[CaseScores], store_answers: bool) -> Built {
    built_with(
        scores,
        Vary {
            store_answers,
            ..Vary::default()
        },
    )
}

/// Exchange the arms and the delta changes sign, lost and gained change places, and the
/// verdict follows: a significant drop one way is not a regression the other way.
#[test]
fn swapping_the_arms_negates_the_delta() {
    let (_, _, scores) = fixture();
    let swapped: Vec<CaseScores> = scores
        .iter()
        .map(|s| CaseScores {
            served: s.candidate.clone(),
            candidate: s.served.clone(),
            errors: vec![],
        })
        .collect();
    let (a, b) = (built(&scores, true), built(&swapped, true));
    let (pa, pb) = (a.block.paired.unwrap(), b.block.paired.unwrap());
    assert!(pa.delta < 0.0);
    assert!((pa.delta + pb.delta).abs() < 1e-12);
    assert!((pa.z.unwrap() + pb.z.unwrap()).abs() < 1e-9);
    assert!((pa.p - pb.p).abs() < 1e-12);
    assert_eq!(a.block.transitions.lost, b.block.transitions.gained);
    assert_eq!(a.block.transitions.gained, b.block.transitions.lost);
    assert_eq!(a.block.manifest_sha256, b.block.manifest_sha256);
    assert_eq!(a.served.mean, b.candidate.mean);
    assert_eq!(
        (a.block.status.as_str(), b.block.status.as_str()),
        ("regressed", "passed")
    );
    assert_eq!(a.block.window.scrubbed, 1);
}

/// `--no-store-answers`: the flips still name the events, and carry no text.
#[test]
fn flips_carry_answers_only_when_answers_are_stored() {
    let (_, _, scores) = fixture();
    let kept = built(&scores, true);
    assert_eq!(
        kept.block.flips.lost[0].served_answer.as_deref(),
        Some("served 0")
    );
    assert_eq!(
        kept.block.flips.lost[0].candidate_answer.as_deref(),
        Some("candidate 0")
    );
    let dropped = built(&scores, false);
    assert_eq!(dropped.block.flips.lost.len(), kept.block.flips.lost.len());
    assert!(dropped
        .block
        .flips
        .lost
        .iter()
        .all(|f| f.served_answer.is_none() && f.candidate_answer.is_none()));
    // One verdict per arm is not a test: no paired block, and the status says so.
    let one = built(&scores[..1], true);
    assert!(one.block.paired.is_none());
    assert_eq!(one.block.status, "no_baseline");
}

/// The exact test on the flips rides beside the z: five lost against one gained is
/// `2·(C(6,0)+C(6,1))/2⁶`.
#[test]
fn the_paired_block_carries_the_exact_mcnemar_p_on_the_flips() {
    let (_, _, scores) = fixture();
    let b = built(&scores, true).block;
    assert_eq!((b.transitions.lost, b.transitions.gained), (5, 1));
    let p = b.paired.expect("six pairs");
    assert!((p.mcnemar_p.expect("computed") - 14.0 / 64.0).abs() < 1e-12);
    // Judge-scored: nothing anchors the scores, and the block does not claim otherwise.
    assert_eq!(p.source, None);
    let anchored = built_with(
        &scores,
        Vary {
            scorer: Scorer::OutcomeReference,
            ..Vary::default()
        },
    )
    .block;
    assert_eq!(anchored.scored_by, "outcome_reference");
    let q = anchored.paired.expect("six pairs");
    assert_eq!(q.source, Some(AnchorSource::Outcome));
    // Same verdicts in, same arithmetic out: only the provenance differs.
    assert!((q.delta - p.delta).abs() < 1e-12 && (q.p - p.p).abs() < 1e-12);
}

/// The floor is the A/A replay's own disagreement when this replay is the A/A, the earlier
/// measurement when one was handed in, and `null` — not zero — when nobody measured.
#[test]
fn the_aa_floor_is_measured_handed_in_or_null() {
    let (_, _, scores) = fixture();
    let plain = built(&scores, true).block;
    assert!(!plain.aa && plain.aa_floor.is_none());
    assert!(serde_json::to_value(&plain).unwrap()["aa_floor"].is_null());

    let aa = built_with(
        &scores,
        Vary {
            aa: true,
            ..Vary::default()
        },
    )
    .block;
    let floor = aa.aa_floor.expect("an A/A replay measures its own floor");
    assert!(aa.aa);
    assert_eq!((floor.run_id.as_str(), floor.n), ("rid", 6));
    assert!((floor.disagreement - 1.0).abs() < 1e-12);

    let earlier = AaFloor {
        run_id: "aa-run".into(),
        disagreement: 0.04,
        n: 50,
    };
    let later = built_with(
        &scores,
        Vary {
            aa_floor: Some(earlier.clone()),
            ..Vary::default()
        },
    )
    .block;
    assert_eq!(later.aa_floor, Some(earlier));
}

/// A replay its cost ceiling stopped is `partial` whatever the requests that fit would have
/// said, and the calls it reports are the ones that reached the engine.
#[test]
fn a_replay_the_ceiling_stopped_is_partial_and_counts_only_what_was_asked() {
    let (_, mut candidates, mut scores) = fixture();
    candidates[5] = Err(NOT_ASKED.to_string());
    scores[5].candidate = None;
    let b = built_with(
        &scores,
        Vary {
            halted: true,
            candidates: Some(candidates),
            ..Vary::default()
        },
    )
    .block;
    assert_eq!(b.status, "partial");
    assert_eq!((b.candidate.calls, b.transitions.void), (5, 1));
}
