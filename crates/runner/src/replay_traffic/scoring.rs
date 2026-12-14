//! Running a scorer over the cohort, whichever one it is.
//!
//! [`super::score::plan`] decides which scorer is the verdict and which rides beside it; this is
//! what makes either of them run and come back in one shape, so the orchestrator treats "scored by
//! outcome" and "scored by judge" identically from here on.

use anyhow::{Context, Result};

use lighttrack_core::{Derivation, OutcomePolicy, ReplayJudge, Rubric};
use lighttrack_engine::EngineConfig;

use super::policy::{policy_label, scored_by};
use super::score::{CaseScores, Cohort, Scorer};
use super::{score_judge, score_outcome};
use crate::cli::Cli;
use crate::judge_spec::Judge;

/// What each scorer needs, for the ones that are available.
pub(crate) struct Scorers<'a> {
    pub(crate) cli: &'a Cli,
    pub(crate) http: &'a reqwest::blocking::Client,
    pub(crate) engine: &'a EngineConfig,
    pub(crate) project: &'a str,
    pub(crate) judge: Option<(&'a Judge, &'a Rubric)>,
    pub(crate) outcome: Option<(&'a OutcomePolicy, &'a [Derivation])>,
}

/// One scorer's work over the cohort.
pub(crate) struct Scoring {
    pub(crate) scorer: Scorer,
    pub(crate) scores: Vec<CaseScores>,
    pub(crate) judge: Option<ReplayJudge>,
    /// `<name>@v<n>` when outcome-scored.
    pub(crate) policy: Option<String>,
    /// Who the verdicts are recorded as scored by.
    pub(crate) scored_by: String,
    pub(crate) rubric_label: String,
    pub(crate) rubric_id: Option<String>,
}

impl Scoring {
    /// The judge's standing as a gate reads it. An outcome-scored verdict has no judge to
    /// distrust.
    pub(crate) fn trust(&self) -> Option<String> {
        match self.scorer {
            Scorer::OutcomeReference => Some(crate::gate::TRUST_NOT_APPLICABLE.to_string()),
            Scorer::Judge => self.judge.as_ref().and_then(|j| j.trust.clone()),
        }
    }
}

impl Scorers<'_> {
    pub(crate) fn run(&self, scorer: Scorer, cohort: &Cohort<'_>) -> Result<Scoring> {
        match scorer {
            Scorer::Judge => {
                let (judge, rubric) = self
                    .judge
                    .context("the judge was planned as a scorer without a rubric")?;
                let (scores, block) = score_judge::score_cohort(
                    self.cli,
                    self.http,
                    self.engine,
                    self.project,
                    judge,
                    rubric,
                    cohort,
                );
                Ok(Scoring {
                    scorer,
                    scores,
                    scored_by: block.model.clone(),
                    judge: Some(block),
                    policy: None,
                    rubric_label: judge.label().to_string(),
                    rubric_id: Some(rubric.id.clone()),
                })
            }
            Scorer::OutcomeReference => {
                let (policy, anchors) = self
                    .outcome
                    .context("the outcome reference was planned as a scorer without a policy")?;
                Ok(Scoring {
                    scorer,
                    scores: score_outcome::by_outcome(policy, cohort, anchors),
                    judge: None,
                    policy: Some(policy_label(policy)),
                    scored_by: scored_by(policy),
                    rubric_label: scored_by(policy),
                    // Not the policy's `rubric_id`: that names the rubric a derived *label* is
                    // for. A reference comparison is not a verdict under that rubric's dimensions.
                    rubric_id: None,
                })
            }
        }
    }
}
