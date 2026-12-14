//! Scoring both arms of a replay.
//!
//! [`ScoreBy`] is what the operator asked for and [`Scorer`] is what applies; the report names the
//! latter in `scored_by`. There are two: the **outcome reference** ([`super::score_outcome`]) —
//! both arms compared with what an outcome recorded as the right answer, no judge involved — and
//! the rubric **judge** ([`super::score_judge`]). `auto` takes the first that applies, in that
//! order, and [`plan`] is where that is decided.
//!
//! When both can score the cohort, both do: one is the verdict and the other rides beside it
//! (`also`), because a regression the judge passes on both sides is exactly what the second
//! reading is for.

use anyhow::{bail, Result};

use lighttrack_core::{ArmVerdict, ScoreDetail, SCORED_BY_JUDGE, SCORED_BY_OUTCOME};

use super::candidate_arm::Generated;
use super::select::Replayable;

/// `--score-by`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ScoreBy {
    Auto,
    Outcome,
    Judge,
}

impl ScoreBy {
    pub(crate) fn parse(s: &str) -> Result<ScoreBy> {
        match s {
            "auto" => Ok(ScoreBy::Auto),
            "outcome" => Ok(ScoreBy::Outcome),
            "judge" => Ok(ScoreBy::Judge),
            other => bail!("--score-by '{other}' is not one of auto | outcome | judge"),
        }
    }
}

/// The scorer a replay actually ran under.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Scorer {
    Judge,
    OutcomeReference,
}

impl Scorer {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Scorer::Judge => SCORED_BY_JUDGE,
            Scorer::OutcomeReference => SCORED_BY_OUTCOME,
        }
    }
}

/// What is known about each scorer before either runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Available {
    /// A policy with a reference comparator was found for the project.
    pub(crate) policy: bool,
    /// Sampled requests whose outcomes that policy settles with a reference.
    pub(crate) covered: usize,
    pub(crate) sampled: usize,
    /// `--rubric` was given.
    pub(crate) rubric: bool,
}

/// Which scorer decides the verdict, and which (if any) is run beside it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Plan {
    pub(crate) verdict: Scorer,
    pub(crate) also: Option<Scorer>,
}

/// Decide the scorers. `auto` takes the outcome reference only when it covers **every** sampled
/// request — a verdict over the half of the traffic someone happened to act on is a different
/// cohort from the one that was drawn — and the judge otherwise. Asking for a scorer by name gets
/// that scorer or a refusal that says what it lacks; it never falls through to the other.
pub(crate) fn plan(asked: ScoreBy, a: Available) -> Result<Plan> {
    let outcome_some = a.policy && a.covered > 0;
    let outcome_all = outcome_some && a.covered == a.sampled;
    let need_policy = "no outcome policy with a reference comparator applies to this project \
                       (write one with `lt outcomes policy put`, or name it with --policy)";
    let verdict = match asked {
        ScoreBy::Outcome if !a.policy => bail!("--score-by outcome: {need_policy}"),
        ScoreBy::Outcome if !outcome_some => bail!(
            "--score-by outcome: none of the {} sampled requests has a settled outcome with a \
             reference under the policy — nothing to score against",
            a.sampled
        ),
        ScoreBy::Outcome => Scorer::OutcomeReference,
        ScoreBy::Judge if !a.rubric => bail!(
            "a judge-scored replay needs --rubric <id>: the stored rubric both arms are scored under"
        ),
        ScoreBy::Judge => Scorer::Judge,
        ScoreBy::Auto if outcome_all => Scorer::OutcomeReference,
        ScoreBy::Auto if a.rubric => Scorer::Judge,
        ScoreBy::Auto if !a.policy => bail!(
            "no scorer applies: {need_policy}, and no --rubric <id> was given for the judge"
        ),
        ScoreBy::Auto => bail!(
            "no scorer applies: the outcome policy settles {} of the {} sampled requests (auto \
             needs all of them — pass --score-by outcome to score the ones it does), and no \
             --rubric <id> was given for the judge",
            a.covered,
            a.sampled
        ),
    };
    let also = match verdict {
        Scorer::OutcomeReference => a.rubric.then_some(Scorer::Judge),
        Scorer::Judge => outcome_some.then_some(Scorer::OutcomeReference),
    };
    Ok(Plan { verdict, also })
}

/// What every scorer reads: the sampled requests and what the candidate answered to each, in the
/// same order. A candidate that could not answer is `Err(reason)`.
#[derive(Clone, Copy)]
pub(crate) struct Cohort<'a> {
    pub(crate) sampled: &'a [Replayable],
    pub(crate) candidates: &'a [std::result::Result<Generated, String>],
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
    /// What someone did with the served answer, settled by the policy (the deciding outcome's id).
    /// Only ever a served-arm verdict: an outcome is about the answer it was given for.
    Outcome(String),
    /// The answer compared with the reference that outcome recorded.
    Reference,
}

impl Source {
    /// The word a run's case list carries.
    pub(crate) fn as_str(&self) -> &'static str {
        match self {
            Source::Judged => "judged",
            Source::Reused(_) => "reused",
            Source::Identical => "identical",
            Source::Outcome(_) => "outcome",
            Source::Reference => "reference",
        }
    }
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
            // Not the judge's work.
            Source::Outcome(_) | Source::Reference => {}
        }
    }
    t
}

#[cfg(test)]
mod tests {
    use super::*;

    fn available(policy: bool, covered: usize, rubric: bool) -> Available {
        Available {
            policy,
            covered,
            sampled: 10,
            rubric,
        }
    }

    #[test]
    fn auto_takes_the_outcome_reference_only_when_it_covers_every_request() {
        let auto = |a| plan(ScoreBy::parse("auto").unwrap(), a);
        let full = auto(available(true, 10, false)).unwrap();
        assert_eq!(full.verdict.as_str(), "outcome_reference");
        assert_eq!(full.also, None);
        // Both available: the outcome decides and the judge rides beside it.
        let both = auto(available(true, 10, true)).unwrap();
        assert_eq!(
            (both.verdict, both.also),
            (Scorer::OutcomeReference, Some(Scorer::Judge))
        );
        // Partly covered: the judge decides, and the outcome reading is still shown.
        let part = auto(available(true, 4, true)).unwrap();
        assert_eq!(
            (part.verdict, part.also),
            (Scorer::Judge, Some(Scorer::OutcomeReference))
        );
        assert_eq!(part.verdict.as_str(), "judge");
        let none = auto(available(false, 0, true)).unwrap();
        assert_eq!((none.verdict, none.also), (Scorer::Judge, None));
        // Nothing applies: refused with what each scorer lacks, never an empty pass.
        let err = auto(available(true, 4, false)).unwrap_err().to_string();
        assert!(
            err.contains("settles 4 of the 10") && err.contains("--rubric"),
            "{err}"
        );
        let err = auto(available(false, 0, false)).unwrap_err().to_string();
        assert!(err.contains("no scorer applies"), "{err}");
    }

    #[test]
    fn a_scorer_asked_for_by_name_is_that_scorer_or_a_refusal() {
        let by = |s: &str, a| plan(ScoreBy::parse(s).unwrap(), a);
        // Explicitly by outcome: the covered requests are scored, the rest are void.
        let part = by("outcome", available(true, 4, false)).unwrap();
        assert_eq!(part.verdict, Scorer::OutcomeReference);
        let err = by("outcome", available(false, 0, true))
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("no outcome policy with a reference comparator"),
            "{err}"
        );
        let err = by("outcome", available(true, 0, true))
            .unwrap_err()
            .to_string();
        assert!(err.contains("none of the 10 sampled requests"), "{err}");
        // By judge with full outcome coverage: the judge still decides.
        let judge = by("judge", available(true, 10, true)).unwrap();
        assert_eq!(
            (judge.verdict, judge.also),
            (Scorer::Judge, Some(Scorer::OutcomeReference))
        );
        let err = by("judge", available(true, 10, false))
            .unwrap_err()
            .to_string();
        assert!(err.contains("needs --rubric"), "{err}");
        let err = ScoreBy::parse("vibes").unwrap_err().to_string();
        assert!(
            err.contains("'vibes' is not one of auto | outcome | judge"),
            "{err}"
        );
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
            // An outcome-scored pair is nobody's judge call.
            CaseScores {
                served: arm(Source::Outcome("o1".into())),
                candidate: arm(Source::Reference),
                errors: vec![],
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
