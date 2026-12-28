//! The staged cycle: read whole traces, screen them for little or nothing, and spend a fixed
//! number of judge calls on the ones that earned it. Runs only when a flag asks for it.

use anyhow::{bail, Result};
use lighttrack_core::{Screener, TraceEvidence};
use lighttrack_engine::EngineConfig;

use super::admission::{admit, random_slice};
use super::estimate::Expected;
use super::judging::{judge_and_post, Eligible};
use super::read::{read_window, Read};
use super::screening::{candidates, look, missing, recall, to_store};
use super::screens;
use super::stages::{Purse, ScreenReport, StageReport};
use super::Params;
use crate::budget::Budget;
use crate::cli::Cli;
use crate::cycle::{CycleStats, RetryLedger};
use crate::judge_spec::Judge;

pub(super) fn cycle(
    cli: &Cli,
    http: &reqwest::blocking::Client,
    engine: &EngineConfig,
    p: &Params,
    judge: &Judge,
    ledger: &mut RetryLedger,
) -> Result<CycleStats> {
    let mut stats = CycleStats::default();
    if p.screen.is_some() || p.evidence == TraceEvidence::Trace {
        screens::check(cli, http, p.project)?;
    }
    let screen_engine = match &p.screen {
        Some(Screener::Model(spec)) => Some(EngineConfig {
            model: spec.clone(),
            ..engine.clone()
        }),
        _ => None,
    };
    let window = read_window(
        cli,
        http,
        p,
        judge,
        ledger,
        screen_engine.is_some(),
        &mut stats,
    )?;
    let traces = &window.traces;
    let mut report = StageReport {
        read: traces.len() + window.no_text,
        no_text: window.no_text,
        covered: traces.iter().filter(|t| t.judged).count(),
        ..Default::default()
    };

    let prices = crate::bench::fetch_prices(cli, http);
    let ceiling = Budget::new(cli.max_cost);
    let screen_purse = screen_engine
        .as_ref()
        .map(|e| Purse::new(&ceiling, &prices, e));
    let judge_purse = Purse::new(&ceiling, &prices, engine);

    let mut seen = candidates(traces);
    let slice = match p.screen {
        Some(_) => random_slice(&seen, p.budget, p.random_share),
        None => Vec::new(),
    };
    let mut looks = match &p.screen {
        Some(s) => recall(cli, http, p, s, traces, &slice)?,
        None => Vec::new(),
    };

    // Said before the first paid call, and all there is to a plan.
    let open = || traces.iter().filter(|t| !t.judged);
    let verdicts = match judge.calls_model() {
        true => open().count().min(p.budget.unwrap_or(usize::MAX)),
        false => 0,
    };
    println!(
        "estimate for this cycle ({}; one repair re-ask can be added to any call):",
        match ceiling.limit_usd() {
            Some(c) => format!("billed calls stop at --max-cost ${c:.2}"),
            None => "no --max-cost".to_string(),
        }
    );
    if let Some(purse) = &screen_purse {
        let todo = missing(traces, &looks);
        let e = Expected::screens(todo.iter().map(|&i| &traces[i]));
        println!("{}", e.line("screen", purse, &prices));
    }
    let e = Expected::verdicts(open(), verdicts);
    println!("{}", e.line("judge", &judge_purse, &prices));
    if p.plan {
        println!(
            "plan: {} trace(s) read, {} with no stored text to read, {} already judged. No model \
             was called and nothing was stored.",
            report.read, report.no_text, report.covered
        );
        stats.stages = Some(report);
        return Ok(stats);
    }

    let chosen: Vec<usize> = match &p.screen {
        None => (0..traces.len()).filter(|&i| !traces[i].judged).collect(),
        Some(screener) => {
            let failed = look(
                screen_engine.as_ref().unwrap_or(engine),
                p,
                screener,
                traces,
                &mut looks,
                ledger,
                screen_purse.as_ref(),
                // Written again below with its admission, and that write is the one that must not
                // fail, so a refusal here only costs the head start.
                &|s| {
                    if let Err(e) = screens::store(cli, http, std::slice::from_ref(s)) {
                        eprintln!("  ! a screen was not saved yet: {e:#}");
                    }
                },
            );
            for (c, l) in seen.iter_mut().zip(&looks) {
                c.suspicion = l.screen.as_ref().map(|s| s.suspicion);
            }
            let admitted = admit(&seen, &slice, p.budget, p.errors_always);
            // Stored before the judge runs: the screens are paid for by now, and a verdict whose
            // admission was never recorded could not be told from a random one later.
            screens::store(cli, http, &to_store(p, traces, &looks, &slice, &admitted))?;
            let fresh = looks.iter().filter(|l| l.fresh).count();
            let reused = traces
                .iter()
                .zip(&looks)
                .filter(|(t, l)| !t.judged && l.screen.is_some() && !l.fresh)
                .count();
            report.screen = Some(ScreenReport {
                screener: screener.id(),
                fresh,
                reused,
                failed,
                budget: p.budget,
                admitted: admitted.iter().map(|(_, by)| *by).collect(),
                spend: screen_purse.as_ref().map(Purse::tally).unwrap_or_default(),
            });
            admitted.into_iter().map(|(i, _)| i).collect()
        }
    };

    report.shortened = chosen.iter().filter(|&&i| traces[i].shortened).count();
    let eligible: Vec<Eligible> = chosen.iter().map(|&i| handed(&traces[i])).collect();
    judge_and_post(
        cli,
        http,
        engine,
        p,
        judge,
        ledger,
        &eligible,
        Some(&judge_purse),
        &mut stats,
    );
    report.judge = judge_purse.tally();
    for l in report.lines() {
        println!("{l}");
    }
    if report.screened_nothing() && stats.scored == 0 {
        bail!("every screening call failed, so no trace was ranked or judged; see the lines above");
    }
    stats.stages = Some(report);
    Ok(stats)
}

fn handed(t: &Read) -> Eligible {
    Eligible {
        trace_id: t.trace_id.clone(),
        input: t.input.clone(),
        output: t.output.clone(),
    }
}
