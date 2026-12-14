//! Scoring both arms of a replay.
//!
//! [`ScoreBy`] is what the operator asked for and [`Scorer`] is what applies; the report names the
//! latter in `scored_by`. Only the rubric judge exists in this build, so `auto` resolves to it.
//!
//! The judge is called as little as the evidence allows, because every call it does not make is a
//! verdict that cannot disagree with itself: a served answer this judge already scored under this
//! rubric keeps that verdict, and a candidate answer byte-identical to the served one takes the
//! served verdict outright — same text, same verdict, by construction rather than by luck.

use std::collections::HashMap;

use anyhow::{bail, Result};

use lighttrack_core::replay_fold::sha256_hex;
use lighttrack_core::{ArmVerdict, ScoreDetail, SCORED_BY_JUDGE};
use lighttrack_engine::EngineConfig;

use super::candidate_arm::Generated;
use super::select::Replayable;
use super::served_arm::StoredVerdict;
use crate::judge_spec::Judge;
use crate::util::parallel_map;

/// `--score-by`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ScoreBy {
    Auto,
    Judge,
}

impl ScoreBy {
    pub(crate) fn parse(s: &str) -> Result<ScoreBy> {
        match s {
            "auto" => Ok(ScoreBy::Auto),
            "judge" => Ok(ScoreBy::Judge),
            other => bail!("--score-by '{other}' is not one of auto | judge"),
        }
    }

    /// Which scorer applies. `auto` picks the first that does; with one scorer that is the judge.
    pub(crate) fn resolve(self) -> Scorer {
        match self {
            ScoreBy::Auto | ScoreBy::Judge => Scorer::Judge,
        }
    }
}

/// The scorer a replay actually ran under.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Scorer {
    Judge,
}

impl Scorer {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Scorer::Judge => SCORED_BY_JUDGE,
        }
    }
}

/// Where an arm's verdict came from.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Source {
    /// A judge call made by this replay.
    Judged,
    /// A verdict already stored on the served event (the score's id).
    Reused(String),
    /// The candidate's answer is byte-identical to the served one: the served verdict, no call.
    Identical,
}

/// One arm's verdict on one request, with what is needed to record it.
#[derive(Debug, Clone)]
pub(crate) struct Scored {
    pub(crate) verdict: ArmVerdict,
    pub(crate) source: Source,
    pub(crate) reasoning: String,
    pub(crate) detail: ScoreDetail,
    pub(crate) cost_usd: Option<f64>,
}

/// Both arms of one request. `None` = no verdict for that arm, with the reason in `errors`.
#[derive(Debug, Clone, Default)]
pub(crate) struct CaseScores {
    pub(crate) served: Option<Scored>,
    pub(crate) candidate: Option<Scored>,
    pub(crate) errors: Vec<String>,
}

/// What the judge scorer runs with.
pub(crate) struct JudgeCtx<'a> {
    pub(crate) engine: &'a EngineConfig,
    pub(crate) judge: &'a Judge,
    /// Stored verdicts on the sampled events by this judge under this rubric, by event id.
    pub(crate) stored: &'a HashMap<String, StoredVerdict>,
}

impl JudgeCtx<'_> {
    fn call(&self, input: &str, output: &str) -> std::result::Result<Scored, String> {
        let v = self
            .judge
            .judge(self.engine, input, output)
            .map_err(|f| format!("{:#}", f.error))?;
        if v.max <= 0.0 {
            return Err("the judge returned a verdict with no scale".to_string());
        }
        Ok(Scored {
            verdict: ArmVerdict {
                score: v.value / v.max,
                pass: v.pass,
            },
            source: Source::Judged,
            reasoning: v.reasoning,
            detail: v.detail,
            cost_usd: v.cost_usd,
        })
    }

    fn one(
        &self,
        ev: &Replayable,
        candidate: &std::result::Result<Generated, String>,
    ) -> CaseScores {
        let mut out = CaseScores::default();
        out.served = match self.stored.get(&ev.event_id) {
            Some(s) => Some(Scored {
                verdict: s.verdict,
                source: Source::Reused(s.score_id.clone()),
                reasoning: String::new(),
                detail: ScoreDetail::default(),
                cost_usd: None,
            }),
            None => match self.call(&ev.user, &ev.served_output) {
                Ok(s) => Some(s),
                Err(e) => {
                    out.errors.push(format!("served verdict: {e}"));
                    None
                }
            },
        };
        let answer = match candidate {
            Ok(g) => &g.answer,
            Err(e) => {
                out.errors.push(format!("candidate answer: {e}"));
                return out;
            }
        };
        let identical = sha256_hex(answer.as_bytes()) == sha256_hex(ev.served_output.as_bytes());
        out.candidate = match (&out.served, identical) {
            (Some(served), true) => Some(Scored {
                verdict: served.verdict,
                source: Source::Identical,
                reasoning: "byte-identical to the served answer: the served verdict stands"
                    .to_string(),
                detail: ScoreDetail::default(),
                cost_usd: None,
            }),
            _ => match self.call(&ev.user, answer) {
                Ok(s) => Some(s),
                Err(e) => {
                    out.errors.push(format!("candidate verdict: {e}"));
                    None
                }
            },
        };
        out
    }
}

/// Judge-score every sampled request, both arms, at most `jobs` requests at a time. Results are in
/// `sampled` order. Nothing is posted here — recording is the caller's sequential fold.
pub(crate) fn by_judge(
    ctx: &JudgeCtx<'_>,
    sampled: &[Replayable],
    candidates: &[std::result::Result<Generated, String>],
    jobs: usize,
) -> Vec<CaseScores> {
    parallel_map(sampled.len(), jobs, |i| {
        ctx.one(&sampled[i], &candidates[i])
    })
}

/// How the judge's work divided, for the report's `judge` block.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct JudgeTally {
    pub(crate) calls: u32,
    pub(crate) reused: u32,
    pub(crate) identical: u32,
}

pub(crate) fn tally(scores: &[CaseScores]) -> JudgeTally {
    let mut t = JudgeTally::default();
    for arm in scores
        .iter()
        .flat_map(|c| [c.served.as_ref(), c.candidate.as_ref()])
        .flatten()
    {
        match arm.source {
            Source::Judged => t.calls += 1,
            Source::Reused(_) => t.reused += 1,
            Source::Identical => t.identical += 1,
        }
    }
    t
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_resolves_to_the_judge_and_the_report_names_it() {
        assert_eq!(ScoreBy::parse("auto").unwrap().resolve(), Scorer::Judge);
        assert_eq!(ScoreBy::parse("judge").unwrap().resolve().as_str(), "judge");
        // `outcome` is a scorer this build does not have; it is refused by name, not ignored.
        let err = ScoreBy::parse("outcome").unwrap_err().to_string();
        assert!(err.contains("'outcome' is not one of"), "{err}");
    }

    #[test]
    fn the_tally_counts_calls_reuse_and_identical_answers_apart() {
        let arm = |source| {
            Some(Scored {
                verdict: ArmVerdict {
                    score: 1.0,
                    pass: true,
                },
                source,
                reasoning: String::new(),
                detail: ScoreDetail::default(),
                cost_usd: None,
            })
        };
        let scores = vec![
            CaseScores {
                served: arm(Source::Reused("s1".into())),
                candidate: arm(Source::Identical),
                errors: vec![],
            },
            CaseScores {
                served: arm(Source::Judged),
                candidate: arm(Source::Judged),
                errors: vec![],
            },
            CaseScores {
                served: arm(Source::Judged),
                candidate: None,
                errors: vec!["candidate answer: boom".into()],
            },
        ];
        assert_eq!(
            tally(&scores),
            JudgeTally {
                calls: 3,
                reused: 1,
                identical: 1
            }
        );
    }
}
