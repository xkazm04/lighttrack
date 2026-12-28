//! The screening stage: give every trace a suspicion once, and say which traces that admits.

use anyhow::Result;
use lighttrack_core::time::Timestamp;
use lighttrack_core::{AdmittedBy, Screener, TraceScreen, RULES_SCREENER};
use lighttrack_engine::{run_trace_screen_accounted, EngineConfig, ScreenOutcome};

use super::admission::Candidate;
use super::read::Read;
use super::rules::{self, Cohort};
use super::screens;
use super::stages::Purse;
use super::Params;
use crate::cli::Cli;
use crate::cycle::RetryLedger;
use crate::judge_spec::JudgeFailure;
use crate::util::{parallel_map, short};

/// Longest reason kept from a model screener, in bytes: the API refuses a longer signal, and with
/// it the whole batch.
const MAX_REASON_BYTES: usize = 200;

/// What is known about one trace once it was screened, or could not be.
pub(super) struct Look {
    /// By the configured screener: found stored, or made now. `None` when its call failed or was
    /// not made.
    pub(super) screen: Option<TraceScreen>,
    /// Made in this cycle, so not stored yet.
    pub(super) fresh: bool,
    /// What the free rules said, used for the record of a trace the model could not screen.
    rules: (f64, Vec<&'static str>),
}

pub(super) fn candidates(traces: &[Read]) -> Vec<Candidate> {
    traces
        .iter()
        .map(|t| Candidate {
            trace_id: t.trace_id.clone(),
            is_error: t.is_error,
            in_sample: t.in_sample,
            judged: t.judged,
            suspicion: None,
        })
        .collect()
}

/// Run the rules over the window and fetch what was already screened. Costs nothing. A judged
/// trace is looked up only when it is in the random `slice`, where its label may need correcting.
pub(super) fn recall(
    cli: &Cli,
    http: &reqwest::blocking::Client,
    p: &Params,
    screener: &Screener,
    traces: &[Read],
    slice: &[usize],
) -> Result<Vec<Look>> {
    let cohort = Cohort::of(traces.iter().map(|t| &t.facts));
    let id = screener.id();
    let find =
        |id: &str, t: &Read| screens::stored(cli, http, p.project, id, &t.trace_id, &t.digest);
    parallel_map(traces.len(), p.jobs, |i| {
        let t = &traces[i];
        let mut screen = None;
        if !t.judged || slice.contains(&i) {
            screen = find(&id, t)?;
            // A trace the model never screened was recorded under the rules.
            if screen.is_none() && t.judged && *screener != Screener::Rules {
                screen = find(RULES_SCREENER, t)?;
            }
        }
        Ok(Look {
            screen,
            fresh: false,
            rules: rules::screen(&t.facts, &cohort),
        })
    })
    .into_iter()
    .collect()
}

/// The traces still to be looked at.
pub(super) fn missing(traces: &[Read], looks: &[Look]) -> Vec<usize> {
    (0..traces.len())
        .filter(|&i| !traces[i].judged && looks[i].screen.is_none())
        .collect()
}

/// Screen what `missing` named. One failed call leaves that trace without a suspicion and the
/// others untouched. Each answer is handed to `save` as soon as it is paid for, not at the end: a
/// run stopped at the last call would otherwise pay for all of them again. Returns how many failed.
#[allow(clippy::too_many_arguments)]
pub(super) fn look(
    engine: &EngineConfig,
    p: &Params,
    screener: &Screener,
    traces: &[Read],
    looks: &mut [Look],
    ledger: &mut RetryLedger,
    purse: Option<&Purse>,
    save: &(dyn Fn(&TraceScreen) + Sync),
) -> usize {
    let todo = missing(traces, looks);
    let Some(purse) = purse else {
        for i in todo {
            let (suspicion, signals) = looks[i].rules.clone();
            let signals = signals.into_iter().map(String::from).collect();
            looks[i].screen = Some(record(p, &traces[i], screener.id(), suspicion, signals));
            looks[i].fresh = true;
        }
        return 0;
    };
    // A trace the model cannot read (too long, refused) would otherwise be paid for every cycle.
    let attempts = |i: usize| format!("screen:{}", traces[i].trace_id);
    let todo: Vec<usize> = todo
        .into_iter()
        .filter(|&i| ledger.allows(&attempts(i)))
        .collect();
    let outcomes = parallel_map(todo.len(), p.jobs, |n| {
        let i = todo[n];
        purse.open().then(|| {
            let r = run_trace_screen_accounted(
                engine,
                &purse.provider,
                &purse.model,
                &traces[i].screen_text,
                &looks[i].rules.1,
            )
            .map_err(|f| JudgeFailure {
                error: f.error.into(),
                spend: f.spend,
            });
            let cost = purse.pay(r.as_ref().map_or_else(|f| &f.spend, |o| &o.spend));
            r.map(|o| {
                let signals = model_signals(&looks[i].rules.1, &o);
                let mut s = record(p, &traces[i], screener.id(), o.suspicion, signals);
                s.cost_usd = cost;
                save(&s);
                s
            })
        })
    });
    let mut failed = 0;
    for (&i, outcome) in todo.iter().zip(outcomes) {
        match outcome {
            None => {}
            Some(Ok(s)) => {
                ledger.succeeded(&attempts(i));
                looks[i].screen = Some(s);
                looks[i].fresh = true;
            }
            Some(Err(f)) => {
                eprintln!(
                    "  ! trace {} not screened — {:#}",
                    short(&traces[i].trace_id),
                    f.error
                );
                ledger.failed(&attempts(i));
                failed += 1;
            }
        }
    }
    failed
}

/// The rules' signals were given to the model, so they stay beside its reason.
fn model_signals(raised: &[&'static str], o: &ScreenOutcome) -> Vec<String> {
    let mut out: Vec<String> = raised.iter().map(|s| s.to_string()).collect();
    if o.injection_suspected {
        out.push("imitates_prompt_boundary".into());
    }
    let reason = o.reason.trim();
    if !reason.is_empty() {
        let mut end = reason.len().min(MAX_REASON_BYTES);
        while !reason.is_char_boundary(end) {
            end -= 1;
        }
        out.push(reason[..end].to_string());
    }
    out
}

fn record(
    p: &Params,
    t: &Read,
    screener: String,
    suspicion: f64,
    signals: Vec<String>,
) -> TraceScreen {
    TraceScreen {
        id: String::new(),
        project_id: p.project.to_string(),
        trace_id: t.trace_id.clone(),
        screener,
        suspicion,
        signals,
        evidence_digest: t.digest.clone(),
        admitted_by: None,
        cost_usd: None,
        created_at: Timestamp::now(),
    }
}

/// The screens to store: every new one, and every stored one whose admission changed.
///
/// A trace in the random slice is recorded as random even when an earlier cycle judged it on
/// suspicion. It belongs to the sample either way, and leaving it out would drop exactly the
/// suspicious members from the only sample a rate may be estimated from. Once random, a trace
/// stays random.
pub(super) fn to_store(
    p: &Params,
    traces: &[Read],
    looks: &[Look],
    slice: &[usize],
    admitted: &[(usize, AdmittedBy)],
) -> Vec<TraceScreen> {
    let mut out = Vec::new();
    for (i, (t, look)) in traces.iter().zip(looks).enumerate() {
        let now = admitted
            .iter()
            .find(|(a, _)| *a == i)
            .map(|(_, by)| *by)
            .or((t.judged && slice.contains(&i)).then_some(AdmittedBy::Random));
        let before = look.screen.as_ref().and_then(|s| s.admitted_by);
        let label = match before {
            Some(AdmittedBy::Random) => before,
            _ => now.or(before),
        };
        let mut s = match &look.screen {
            Some(s) if look.fresh || label != before => s.clone(),
            Some(_) => continue,
            // Judged or about to be, without a screen: the rules did look at it, and say so. One
            // that was not admitted is left unrecorded, so the next cycle screens it again.
            None if label.is_some() => {
                let (suspicion, signals) = look.rules.clone();
                let signals = signals.into_iter().map(String::from).collect();
                record(p, t, RULES_SCREENER.into(), suspicion, signals)
            }
            None => continue,
        };
        s.admitted_by = label;
        out.push(s);
    }
    out
}

#[cfg(test)]
#[path = "screening_tests.rs"]
mod tests;
