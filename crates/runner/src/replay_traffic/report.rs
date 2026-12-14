//! Folding a replay's two arms into the `replay` report block.
//!
//! The delta and its test are the ones every other run verdict in this runner uses
//! ([`crate::stats::verdict`] over a by-case pairing), so a replay's `regressed` means what a
//! benchmark's does: a significant *negative* paired difference. What is new is the pairing key —
//! the position of an event in the pinned manifest — and the transitions, which keep the gross
//! movement a mean would net away.

use lighttrack_core::candidate::Candidate as CappedAnswer;
use lighttrack_core::stats::paired_z;
use lighttrack_core::{
    fold_replay, ArmVerdict, FlipGroup, ReplayArm, ReplayBlock, ReplayCandidate, ReplayCase,
    ReplayFlip, ReplayFlips, ReplayJudge, ReplayPaired, ReplayServed, ReplayWindow, REPLAY_CLAIM,
};

use super::candidate_arm::{Candidate, Generated};
use super::score::{CaseScores, Scorer};
use super::select::Replayable;
use super::served_arm;
use crate::stats::{values, verdict, CaseScore, PairedEvidence, Summary};

/// Everything a finished replay knows, before it is folded.
pub(crate) struct Inputs<'a> {
    /// `since`, `until`, `name`, `eligible`, `of`, `ineligible` and `strategy` as the selection
    /// left them; `sampled` and `scrubbed` are filled here from what was actually drawn.
    pub(crate) window: ReplayWindow,
    pub(crate) sampled: &'a [Replayable],
    pub(crate) candidates: &'a [Result<Generated, String>],
    pub(crate) scores: &'a [CaseScores],
    pub(crate) candidate: &'a Candidate,
    pub(crate) scorer: Scorer,
    pub(crate) judge: Option<ReplayJudge>,
    pub(crate) served_run_id: &'a str,
    pub(crate) store_answers: bool,
}

/// One arm as a run row records it.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct ArmSummary {
    pub(crate) n: u32,
    pub(crate) mean: Option<f64>,
    pub(crate) pass_rate: Option<f64>,
}

fn summarize(scores: &[CaseScore], passes: usize) -> ArmSummary {
    if scores.is_empty() {
        return ArmSummary::default();
    }
    let n = scores.len();
    ArmSummary {
        n: n as u32,
        mean: Some(Summary::of(&values(scores)).mean),
        pass_rate: Some(passes as f64 / n as f64),
    }
}

/// The folded replay: the block as the candidate arm carries it, and each arm's run summary.
pub(crate) struct Built {
    pub(crate) block: ReplayBlock,
    pub(crate) served: ArmSummary,
    pub(crate) candidate: ArmSummary,
}

fn answer(text: Option<&str>, store: bool) -> Option<String> {
    match (store, text) {
        (true, Some(t)) => Some(CappedAnswer::capped(t).text),
        _ => None,
    }
}

pub(crate) fn build(inp: Inputs<'_>) -> Built {
    let cases: Vec<ReplayCase> = inp
        .sampled
        .iter()
        .zip(inp.scores)
        .map(|(ev, s)| ReplayCase {
            event_id: ev.event_id.clone(),
            input_sha256: inp.candidate.input_sha256(ev),
            served: s.served.as_ref().map(|x| x.verdict),
            candidate: s.candidate.as_ref().map(|x| x.verdict),
        })
        .collect();
    let fold = fold_replay(&cases);
    let passes = |arm: fn(&ReplayCase) -> Option<ArmVerdict>| {
        cases
            .iter()
            .filter(|c| arm(c).is_some_and(|v| v.pass))
            .count()
    };
    let served = summarize(&fold.served, passes(|c| c.served));
    let candidate = summarize(&fold.candidate, passes(|c| c.candidate));

    // The run verdict, unchanged: with no absolute floor, a comparable pairing decides — a
    // significant drop is `regressed`, anything else `passed`; no pairing is `no_baseline`.
    let pairing = fold.pairing().ok();
    let evidence = pairing.as_ref().map(|p| PairedEvidence {
        pairing: p,
        preview_limited: false,
    });
    let sig = verdict(
        None,
        &Summary::of(&values(&fold.candidate)),
        evidence.as_ref(),
        1,
    );
    let paired = pairing
        .as_ref()
        .and_then(|p| paired_z(&p.deltas).map(|z| (p, z)))
        .map(|(p, (delta, z, pv))| ReplayPaired {
            n: p.retained as u32,
            delta,
            z: Some(z).filter(|z| z.is_finite()),
            p: pv,
            mcnemar_p: None,
        });

    let text_of = |id: &str| -> (Option<&str>, Option<&str>) {
        let at = inp.sampled.iter().position(|e| e.event_id == id);
        let served = at.map(|i| inp.sampled[i].served_output.as_str());
        let cand = at
            .and_then(|i| inp.candidates[i].as_ref().ok())
            .map(|g| g.answer.as_str());
        (served, cand)
    };
    let flip = |g: &FlipGroup| {
        let (s, c) = text_of(&g.event_id);
        ReplayFlip {
            event_id: g.event_id.clone(),
            also: g.also.clone(),
            input_sha256: g.input_sha256.clone(),
            served_score: g.served.score,
            candidate_score: g.candidate.score,
            served_answer: answer(s, inp.store_answers),
            candidate_answer: answer(c, inp.store_answers),
        }
    };

    let generated: Vec<&Generated> = inp
        .candidates
        .iter()
        .filter_map(|c| c.as_ref().ok())
        .collect();
    let mut window = inp.window;
    window.sampled = fold.manifest.len() as u32;
    window.scrubbed = inp.sampled.iter().filter(|e| e.scrubbed).count() as u32;
    let block = ReplayBlock {
        arm: ReplayArm::Candidate,
        pair_run: inp.served_run_id.to_string(),
        window,
        manifest_sha256: fold.manifest_sha256.clone(),
        manifest: fold.manifest.clone(),
        served: ReplayServed {
            targets: served_arm::targets(inp.sampled),
            calls: served_arm::GENERATION_CALLS,
        },
        candidate: ReplayCandidate {
            target: inp.candidate.label(),
            // Every request that reached the engine, answered or not.
            calls: inp.candidates.len() as u32,
            system_prompt_sha256: inp.candidate.system_prompt_sha256(),
            cost_usd: generated.iter().map(|g| g.cost_usd).sum(),
        },
        scored_by: inp.scorer.as_str().to_string(),
        policy: None,
        judge: inp.judge,
        paired,
        transitions: fold.transitions,
        flips: ReplayFlips {
            lost: fold.lost.iter().map(flip).collect(),
            gained: fold.gained.iter().map(flip).collect(),
        },
        aa_floor: None,
        status: sig.status.to_string(),
        claim: REPLAY_CLAIM.to_string(),
    };
    Built {
        block,
        served,
        candidate,
    }
}

/// The `GET /v1/replays/{id}` body for a replay that has just run, so the runner prints — and
/// writes to `--report` / `--report-md` — exactly what the API will answer with.
pub(crate) fn as_api_body(built: &Built, replay_id: &str, name: &str) -> serde_json::Value {
    let arm = |run: &str, s: &ArmSummary| serde_json::json!({ "run_id": run, "mean_score": s.mean, "pass_rate": s.pass_rate });
    serde_json::json!({
        "id": replay_id,
        "name": name,
        "status": built.block.status,
        "n_cases": built.block.window.sampled,
        "served": arm(&built.block.pair_run, &built.served),
        "candidate": arm(replay_id, &built.candidate),
        lighttrack_core::REPLAY_KEY: built.block,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::replay_traffic::score::{Scored, Source};
    use chrono::Utc;
    use lighttrack_core::ScoreDetail;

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
                ts: Utc::now(),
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

    fn built(scores: &[CaseScores], store_answers: bool) -> Built {
        let (sampled, candidates, _) = fixture();
        let candidate = Candidate::parse("claude/sonnet@low", None).unwrap();
        build(Inputs {
            window: ReplayWindow::default(),
            sampled: &sampled,
            candidates: &candidates,
            scores,
            candidate: &candidate,
            scorer: Scorer::Judge,
            judge: None,
            served_run_id: "sid",
            store_answers,
        })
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
}
