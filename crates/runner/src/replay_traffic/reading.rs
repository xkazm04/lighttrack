//! One scorer's reading of a cohort: the fold, the paired test and the verdict it supports.
//!
//! A replay can be read twice — by the outcome reference and by the judge — and both readings are
//! computed here by the same code, so the two columns of a side-by-side report differ only in the
//! verdicts that went in, never in the arithmetic.
//!
//! The delta and its test are the ones every other run verdict in this runner uses
//! ([`crate::stats::verdict`] over a by-case pairing), so a replay's `regressed` means what a
//! benchmark's does: a significant *negative* paired difference. Beside it goes the exact McNemar
//! p on the flips, which reads only which side of the bar each answer landed on.

use lighttrack_core::stats::{anchored_paired_delta, mcnemar_exact_p, paired_z, AnchorSource};
use lighttrack_core::{
    fold_replay, ArmVerdict, ReplayAlso, ReplayCase, ReplayFold, ReplayJudge, ReplayPaired,
};

use super::candidate_arm::Candidate;
use super::score::{CaseScores, Cohort, Scorer};
use crate::stats::{values, verdict, CaseScore, PairedEvidence, Summary};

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

/// What one scorer's verdicts over the cohort add up to.
pub(crate) struct Reading {
    pub(crate) fold: ReplayFold,
    pub(crate) served: ArmSummary,
    pub(crate) candidate: ArmSummary,
    /// `None` when fewer than two requests have a verdict on both arms.
    pub(crate) paired: Option<ReplayPaired>,
    /// `passed` | `regressed` | `no_baseline`.
    pub(crate) status: &'static str,
}

pub(crate) fn read(
    cohort: &Cohort<'_>,
    scores: &[CaseScores],
    candidate: &Candidate,
    scorer: Scorer,
) -> Reading {
    let cases: Vec<ReplayCase> = cohort
        .sampled
        .iter()
        .zip(scores)
        .map(|(ev, s)| ReplayCase {
            event_id: ev.event_id.clone(),
            input_sha256: candidate.input_sha256(ev),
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
    let cand = summarize(&fold.candidate, passes(|c| c.candidate));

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
    let mcnemar_p = Some(mcnemar_exact_p(
        fold.transitions.lost,
        fold.transitions.gained,
    ));
    let paired = pairing.as_ref().and_then(|p| match scorer {
        // Scores anchored to what someone did carry their source beside the number.
        Scorer::OutcomeReference => {
            anchored_paired_delta(AnchorSource::Outcome, &p.deltas).map(|d| ReplayPaired {
                n: d.n,
                delta: d.mean_delta,
                z: d.z,
                p: d.p,
                mcnemar_p,
                source: Some(d.source),
            })
        }
        Scorer::Judge => paired_z(&p.deltas).map(|(delta, z, pv)| ReplayPaired {
            n: p.retained as u32,
            delta,
            z: Some(z).filter(|z| z.is_finite()),
            p: pv,
            mcnemar_p,
            source: None,
        }),
    });
    Reading {
        fold,
        served,
        candidate: cand,
        paired,
        status: sig.status,
    }
}

impl Reading {
    /// This reading as the report's second column.
    pub(crate) fn into_also(
        self,
        scorer: Scorer,
        policy: Option<String>,
        judge: Option<ReplayJudge>,
    ) -> ReplayAlso {
        let ids = |g: &[lighttrack_core::FlipGroup]| g.iter().map(|f| f.event_id.clone()).collect();
        ReplayAlso {
            scored_by: scorer.as_str().to_string(),
            policy,
            judge,
            paired: self.paired,
            transitions: self.fold.transitions,
            lost: ids(&self.fold.lost),
            gained: ids(&self.fold.gained),
            status: self.status.to_string(),
        }
    }
}
