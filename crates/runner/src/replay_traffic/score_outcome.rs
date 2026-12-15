//! The outcome reference as a replay's scorer.
//!
//! An outcome is what someone did with an answer after it was served — the labels a maintainer
//! applied, the reply that was actually sent. When the project's outcome policy treats that as a
//! **reference** (the right answer, with comparators that say how an answer is held against it),
//! both arms of a replay can be scored without a judge: the served answer and the candidate's are
//! each compared with the same reference by the same function the derive door uses
//! ([`score_against_reference`]).
//!
//! What does *not* transfer is the outcome itself. A thumbs-up, an edit, a revert are about the
//! answer they were given for; a different answer to the same request has no outcome. So a
//! deciding outcome with no reference scores the served arm only, and the candidate has a verdict
//! on that request only when its answer is byte-identical to the served one.

use anyhow::Result;
use lighttrack_core::time::Timestamp;
use serde::Deserialize;
use serde_json::Value;

use lighttrack_core::replay_fold::sha256_hex;
use lighttrack_core::{
    derive, score_against_reference, ArmVerdict, Derivation, Outcome, OutcomeDecision,
    OutcomePolicy, ScoreDetail,
};

use super::policy::policy_label;
use super::score::{CaseScores, Cohort, Scored, Source};
use super::select::Replayable;
use crate::cli::Cli;
use crate::dataset_import::enc;
use crate::http::get;
use crate::util::parallel_map;

/// Outcomes read per subject, per page, and the pages followed. One answer rarely has more than a
/// handful; past the cap the newest are what the policy's `latest` precedence reads anyway.
const OUTCOME_PAGE: usize = 200;
const MAX_OUTCOME_PAGES: usize = 5;

#[derive(Deserialize)]
struct OutcomePage {
    #[serde(default)]
    outcomes: Vec<Outcome>,
    #[serde(default)]
    next_cursor: Option<String>,
}

fn outcomes_of(
    cli: &Cli,
    http: &reqwest::blocking::Client,
    project: &str,
    subject: &str,
) -> Result<Vec<Outcome>> {
    let mut out = Vec::new();
    let mut cursor: Option<String> = None;
    for _ in 0..MAX_OUTCOME_PAGES {
        let mut path = format!(
            "/v1/outcomes?project={}&subject={}&limit={OUTCOME_PAGE}",
            enc(project),
            enc(subject)
        );
        if let Some(c) = &cursor {
            path.push_str(&format!("&cursor={}", enc(c)));
        }
        let page: OutcomePage = get(cli, http, &path)?;
        out.extend(page.outcomes);
        cursor = page.next_cursor;
        if cursor.is_none() {
            break;
        }
    }
    Ok(out)
}

/// Is `ev` the one successful call of its trace? Only then is an outcome reported against the
/// trace about this answer — the same rule the API's derive applies.
fn sole_success_of_trace(
    cli: &Cli,
    http: &reqwest::blocking::Client,
    project: &str,
    trace: &str,
    ev: &Replayable,
) -> Result<bool> {
    let path = format!(
        "/v1/events?project={}&trace_id={}&status=success&limit=2",
        enc(project),
        enc(trace)
    );
    let rows: Vec<Value> = get(cli, http, &path)?;
    Ok(rows.len() == 1 && rows[0]["id"].as_str() == Some(ev.event_id.as_str()))
}

fn anchor_one(
    cli: &Cli,
    http: &reqwest::blocking::Client,
    project: &str,
    policy: &OutcomePolicy,
    ev: &Replayable,
) -> Result<Derivation> {
    let mut outcomes = outcomes_of(cli, http, project, &format!("event:{}", ev.event_id))?;
    if let Some(trace) = ev.trace_id.as_deref() {
        let on_trace = outcomes_of(cli, http, project, &format!("trace:{trace}"))?;
        if !on_trace.is_empty() && sole_success_of_trace(cli, http, project, trace, ev)? {
            outcomes.extend(on_trace);
        }
    }
    // The served text is held against the reference exactly as the candidate's will be.
    let served = Value::String(ev.served_output.clone());
    Ok(derive(
        &policy.rule,
        Some(&served),
        &outcomes,
        Timestamp::now(),
    ))
}

/// What the policy makes of each sampled request's outcomes, in `sampled` order. A request whose
/// outcomes could not be read is unusable, never guessed.
pub(crate) fn anchors(
    cli: &Cli,
    http: &reqwest::blocking::Client,
    project: &str,
    policy: &OutcomePolicy,
    sampled: &[Replayable],
    jobs: usize,
) -> Vec<Derivation> {
    parallel_map(sampled.len(), jobs, |i| {
        anchor_one(cli, http, project, policy, &sampled[i])
            .unwrap_or_else(|e| Derivation::Unusable(format!("outcomes could not be read: {e:#}")))
    })
}

/// Requests the outcome reference can score on both arms: settled, with a reference.
pub(crate) fn covered(anchors: &[Derivation]) -> usize {
    anchors
        .iter()
        .filter(|a| matches!(a, Derivation::Decided(d) if d.reference.is_some()))
        .count()
}

fn verdict(pass: bool) -> ArmVerdict {
    ArmVerdict {
        score: if pass { 1.0 } else { 0.0 },
        pass,
    }
}

fn scored(pass: bool, source: Source, reasoning: String) -> Scored {
    Scored {
        verdict: verdict(pass),
        source,
        reasoning,
        detail: ScoreDetail::default(),
        cost_usd: None,
    }
}

fn one(
    policy: &OutcomePolicy,
    ev: &Replayable,
    candidate: &std::result::Result<super::candidate_arm::Generated, String>,
    anchor: &Derivation,
) -> CaseScores {
    let mut out = CaseScores::default();
    let d: &OutcomeDecision = match anchor {
        Derivation::Decided(d) => d,
        other => {
            let why = match other {
                Derivation::Pending => "its outcome is younger than the policy's settle window",
                Derivation::NoSignal => "it has no outcome the policy reads",
                Derivation::Unusable(why) => why.as_str(),
                Derivation::Decided(_) => unreachable!("matched above"),
            };
            out.errors.push(format!("no outcome verdict: {why}"));
            return out;
        }
    };
    out.served = Some(scored(
        d.pass,
        Source::Outcome(d.outcome_id.clone()),
        format!("outcome '{}' under {}", d.signal, policy_label(policy)),
    ));
    let answer = match candidate {
        Ok(g) => &g.answer,
        Err(e) => {
            out.errors.push(format!("candidate answer: {e}"));
            return out;
        }
    };
    if sha256_hex(answer.as_bytes()) == sha256_hex(ev.served_output.as_bytes()) {
        out.candidate = Some(scored(
            d.pass,
            Source::Identical,
            "byte-identical to the served answer: the served verdict stands".to_string(),
        ));
        return out;
    }
    let Some(reference) = &d.reference else {
        out.errors.push(format!(
            "candidate verdict: outcome '{}' carries no reference — it is about the served \
             answer and does not score a different one",
            d.signal
        ));
        return out;
    };
    match score_against_reference(&policy.rule, &Value::String(answer.clone()), reference) {
        Ok(pass) => {
            out.candidate = Some(scored(
                pass,
                Source::Reference,
                format!(
                    "compared with the reference of outcome '{}' under {}",
                    d.signal,
                    policy_label(policy)
                ),
            ));
        }
        Err(why) => out.errors.push(format!("candidate verdict: {why}")),
    }
    out
}

/// Score the cohort against the outcome references. Pure: every read already happened in
/// [`anchors`], and no model is called.
pub(crate) fn by_outcome(
    policy: &OutcomePolicy,
    cohort: &Cohort<'_>,
    anchors: &[Derivation],
) -> Vec<CaseScores> {
    cohort
        .sampled
        .iter()
        .zip(cohort.candidates)
        .zip(anchors)
        .map(|((ev, cand), anchor)| one(policy, ev, cand, anchor))
        .collect()
}

#[cfg(test)]
#[path = "score_outcome_tests.rs"]
mod tests;
