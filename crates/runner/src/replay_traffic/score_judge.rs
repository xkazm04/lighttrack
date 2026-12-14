//! The rubric judge as a replay's scorer.
//!
//! The judge is called as little as the evidence allows, because every call it does not make is a
//! verdict that cannot disagree with itself: a served answer this judge already scored under this
//! rubric keeps that verdict, and a candidate answer byte-identical to the served one takes the
//! served verdict outright — same text, same verdict, by construction rather than by luck.

use std::collections::HashMap;

use lighttrack_core::replay_fold::sha256_hex;
use lighttrack_core::{ArmVerdict, JudgeTrustVerdict, ReplayJudge, Rubric, ScoreDetail};
use lighttrack_engine::{parse_judge_spec, EngineConfig};

use super::candidate_arm::Generated;
use super::score::{tally, CaseScores, Cohort, Scored, Source};
use super::select::Replayable;
use super::served_arm::{self, StoredVerdict};
use crate::cli::Cli;
use crate::dataset_import::enc;
use crate::judge_spec::Judge;
use crate::util::parallel_map;

/// Every spelling a stored `scored_by` may carry for this judge: the canonical `provider/model`
/// this runner writes, and the bare model a provider reports back (with and without an effort).
pub(crate) fn judge_names(spec: &str) -> (String, Vec<String>) {
    let (jp, jm) = parse_judge_spec(spec);
    let canonical = format!("{jp}/{jm}");
    let bare = jm.split('@').next().unwrap_or(&jm).to_string();
    let mut names = vec![canonical.clone(), jm, bare];
    names.dedup();
    (canonical, names)
}

/// The judge's standing on this rubric, verbatim from the trust endpoint. A rubric no model
/// judges has no judge to distrust; an unreadable answer is `None`, never a guess.
fn judge_trust(
    cli: &Cli,
    http: &reqwest::blocking::Client,
    project: &str,
    rubric: &Rubric,
    judge: &str,
) -> (Option<String>, Option<String>) {
    if !crate::gate::rubric_is_model_judged(Some(rubric)) {
        return (Some(crate::gate::TRUST_NOT_APPLICABLE.to_string()), None);
    }
    let path = format!(
        "/v1/judges/trust?judge={}&project={}&rubric_id={}",
        enc(judge),
        enc(project),
        enc(&rubric.id)
    );
    match crate::http::get::<JudgeTrustVerdict>(cli, http, &path) {
        Ok(v) => (Some(v.trust.as_str().to_string()), v.label_source),
        Err(e) => {
            eprintln!("  note: could not read the judge's trust ({e:#})");
            (None, None)
        }
    }
}

/// What the judge scorer runs with.
struct JudgeCtx<'a> {
    engine: &'a EngineConfig,
    judge: &'a Judge,
    /// Stored verdicts on the sampled events by this judge under this rubric, by event id.
    stored: &'a HashMap<String, StoredVerdict>,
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
fn by_judge(
    ctx: &JudgeCtx<'_>,
    sampled: &[Replayable],
    candidates: &[std::result::Result<Generated, String>],
    jobs: usize,
) -> Vec<CaseScores> {
    parallel_map(sampled.len(), jobs, |i| {
        ctx.one(&sampled[i], &candidates[i])
    })
}

/// Judge-score the cohort and describe the judge's part in it: the scores, the `judge` block the
/// report carries, and the canonical judge name verdicts are recorded under.
pub(crate) fn score_cohort(
    cli: &Cli,
    http: &reqwest::blocking::Client,
    engine: &EngineConfig,
    project: &str,
    judge: &Judge,
    rubric: &Rubric,
    cohort: &Cohort<'_>,
) -> (Vec<CaseScores>, ReplayJudge) {
    let (sampled, candidates) = (cohort.sampled, cohort.candidates);
    let (canonical, names) = judge_names(&engine.model);
    let stored = served_arm::stored_verdicts(cli, http, project, &rubric.id, &names, sampled);
    let ctx = JudgeCtx {
        engine,
        judge,
        stored: &stored,
    };
    let scores = by_judge(&ctx, sampled, candidates, cli.jobs);
    let t = tally(&scores);
    let (trust, label_source) = judge_trust(cli, http, project, rubric, &canonical);
    let block = ReplayJudge {
        model: canonical,
        rubric_id: rubric.id.clone(),
        trust,
        label_source,
        calls: t.calls,
        reused: t.reused,
        identical: t.identical,
    };
    (scores, block)
}
