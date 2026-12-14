//! Folding a replay into the `replay` report block.
//!
//! The arithmetic is [`super::reading`]'s; this adds what makes the block a record of *this*
//! replay: the window it drew from, both arms' provenance, the flips with both answers readable,
//! the self-disagreement floor beside the delta, and — when both scorers could read the cohort —
//! the other scorer's reading.

use lighttrack_core::candidate::Candidate as CappedAnswer;
use lighttrack_core::{
    AaFloor, FlipGroup, ReplayAlso, ReplayArm, ReplayBlock, ReplayCandidate, ReplayFlip,
    ReplayFlips, ReplayJudge, ReplayServed, ReplayWindow, REPLAY_CLAIM,
};

use super::candidate_arm::{Candidate, Generated};
use super::reading::{read, ArmSummary};
use super::score::{CaseScores, Cohort, Scorer};
use super::served_arm;

/// The status of a replay its cost ceiling stopped before every request was asked. It gates as
/// unverified: a verdict over the requests that happened to fit the budget is not the cohort's.
pub(crate) const STATUS_PARTIAL: &str = "partial";

/// Everything a finished replay knows, before it is folded.
pub(crate) struct Inputs<'a> {
    /// `since`, `until`, `name`, `eligible`, `of`, `ineligible` and `strategy` as the selection
    /// left them; `sampled` and `scrubbed` are filled here from what was actually drawn.
    pub(crate) window: ReplayWindow,
    pub(crate) cohort: Cohort<'a>,
    pub(crate) scores: &'a [CaseScores],
    pub(crate) candidate: &'a Candidate,
    pub(crate) scorer: Scorer,
    /// `<name>@v<n>` when the verdict is outcome-scored.
    pub(crate) policy: Option<String>,
    pub(crate) judge: Option<ReplayJudge>,
    pub(crate) also: Option<ReplayAlso>,
    pub(crate) replay_id: &'a str,
    pub(crate) served_run_id: &'a str,
    /// This replay is the A/A measurement: its floor is its own disagreement.
    pub(crate) aa: bool,
    /// The floor an earlier A/A replay of this traffic measured, when one exists.
    pub(crate) aa_floor: Option<AaFloor>,
    /// The cost ceiling stopped the candidate arm.
    pub(crate) halted: bool,
    pub(crate) store_answers: bool,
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
    let (sampled, candidates) = (inp.cohort.sampled, inp.cohort.candidates);
    let reading = read(&inp.cohort, inp.scores, inp.candidate, inp.scorer);
    let fold = &reading.fold;

    let text_of = |id: &str| -> (Option<&str>, Option<&str>) {
        let at = sampled.iter().position(|e| e.event_id == id);
        let served = at.map(|i| sampled[i].served_output.as_str());
        let cand = at
            .and_then(|i| candidates[i].as_ref().ok())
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

    let generated: Vec<&Generated> = candidates.iter().filter_map(|c| c.as_ref().ok()).collect();
    let asked = candidates
        .iter()
        .filter(|c| !matches!(c, Err(e) if e == super::candidate_arm::NOT_ASKED))
        .count();
    let mut window = inp.window;
    window.sampled = fold.manifest.len() as u32;
    window.scrubbed = sampled.iter().filter(|e| e.scrubbed).count() as u32;
    let aa_floor = if inp.aa {
        AaFloor::measured(inp.replay_id, &fold.transitions)
    } else {
        inp.aa_floor
    };
    let status = if inp.halted {
        STATUS_PARTIAL
    } else {
        reading.status
    };
    let block = ReplayBlock {
        arm: ReplayArm::Candidate,
        pair_run: inp.served_run_id.to_string(),
        window,
        manifest_sha256: fold.manifest_sha256.clone(),
        manifest: fold.manifest.clone(),
        served: ReplayServed {
            targets: served_arm::targets(sampled),
            calls: served_arm::GENERATION_CALLS,
        },
        candidate: ReplayCandidate {
            target: inp.candidate.label(),
            // Every request that reached the engine, answered or not.
            calls: asked as u32,
            system_prompt_sha256: inp.candidate.system_prompt_sha256(),
            cost_usd: generated.iter().map(|g| g.cost_usd).sum(),
        },
        scored_by: inp.scorer.as_str().to_string(),
        policy: inp.policy,
        judge: inp.judge,
        paired: reading.paired,
        transitions: fold.transitions,
        flips: ReplayFlips {
            lost: fold.lost.iter().map(flip).collect(),
            gained: fold.gained.iter().map(flip).collect(),
        },
        aa_floor,
        aa: inp.aa,
        also: inp.also,
        status: status.to_string(),
        claim: REPLAY_CLAIM.to_string(),
    };
    Built {
        block,
        served: reading.served,
        candidate: reading.candidate,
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
#[path = "report_tests.rs"]
mod tests;
