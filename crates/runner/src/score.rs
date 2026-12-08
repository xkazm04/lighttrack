//! `score` / `score-text`: judge stored events or an ad-hoc input/output pair.
//!
//! `score` is **online evaluation**: it judges recent events that carry input+output content,
//! skips events that already have a score (idempotent / re-runnable), and with `--interval` runs
//! as a continuous loop scoring newly-arrived events.
//!
//! Both commands judge under a [`Judge`] — freeform `--rubric` criteria or a structured
//! `--rubric-id` — resolved once by the caller, so the weighted-dimension methodology is reachable
//! from the primary scoring command and not only from `bench` / `score-traces` / `calibrate`.

use std::time::Duration;

use anyhow::Result;
use serde_json::{json, Value};

use lighttrack_core::LlmEvent;
use lighttrack_engine::{parse_judge_spec, EngineConfig};

use crate::cli::Cli;
use crate::cycle::{CycleStats, RetryLedger, MAX_ATTEMPTS};
use crate::http::{get, post};
use crate::judge_spec::{Judge, JudgeFailure, Verdict};
use crate::regression;
use crate::util::{parallel_map, short, value_to_text};

/// Online scoring: judge recent unscored events (with input+output) for a project. With
/// `interval > 0`, loops forever, scoring newly-arrived events each cycle. `jobs` bounds how many
/// events are judged concurrently.
#[allow(clippy::too_many_arguments)]
pub(crate) fn score_recent(
    cli: &Cli,
    http: &reqwest::blocking::Client,
    engine: &EngineConfig,
    judge: &Judge,
    project: Option<&str>,
    prompt_tag: Option<&str>,
    limit: usize,
    interval: u64,
    jobs: usize,
) -> Result<()> {
    score_cycles(
        cli, http, engine, judge, project, prompt_tag, limit, interval, jobs,
    )
    .map(|_| ())
}

/// [`score_recent`] returning the last cycle's counts (the only cycle, for a one-shot run), so a
/// queue job can report what it did. A one-shot cycle that had work and scored none of it is an
/// error; the daemon logs the same condition loudly and carries on.
#[allow(clippy::too_many_arguments)]
pub(crate) fn score_cycles(
    cli: &Cli,
    http: &reqwest::blocking::Client,
    engine: &EngineConfig,
    judge: &Judge,
    project: Option<&str>,
    prompt_tag: Option<&str>,
    limit: usize,
    interval: u64,
    jobs: usize,
) -> Result<CycleStats> {
    if interval > 0 {
        println!(
            "online scoring every {interval}s (judge={}, rubric='{}', limit={limit})",
            engine.model,
            judge.label()
        );
    }
    let mut ledger = RetryLedger::default();
    let mut last = CycleStats::default();
    loop {
        match score_once(
            cli,
            http,
            engine,
            judge,
            project,
            prompt_tag,
            limit,
            jobs,
            &mut ledger,
        ) {
            Ok(st) => {
                println!("{}", st.summary());
                if st.scored_nothing_with_work() {
                    if interval == 0 {
                        return Err(st.failure_error());
                    }
                    eprintln!("ERROR: {}", st.failure_error());
                }
                last = st;
            }
            // A one-shot run propagates so a cron step fails loudly; the daemon logs and carries
            // on, as `score-traces` and `schedule` already do — a scorer that died at the first
            // API blip left every later event unjudged with nothing to show but a dead process.
            Err(e) if interval == 0 => return Err(e),
            Err(e) => eprintln!("scoring pass failed (continuing after {interval}s): {e:#}"),
        }
        if interval == 0 {
            break;
        }
        std::thread::sleep(Duration::from_secs(interval));
    }
    Ok(last)
}

/// One scoring pass: judge recent events that carry content and aren't already scored. Eligible
/// events are judged with up to `jobs` concurrency; results are posted/printed in fetch order so the
/// output is deterministic (identical at any `jobs`). Returns the number newly scored.
#[allow(clippy::too_many_arguments)]
fn score_once(
    cli: &Cli,
    http: &reqwest::blocking::Client,
    engine: &EngineConfig,
    judge: &Judge,
    project: Option<&str>,
    prompt_tag: Option<&str>,
    limit: usize,
    jobs: usize,
    ledger: &mut RetryLedger,
) -> Result<CycleStats> {
    // Ask the server for the unscored work list directly. This replaces the old client-side anti-join
    // that fetched the top-1000 scores and skipped events found among them — which silently re-judged
    // events (burning paid judge calls) once a project passed 1000 scores, and transferred up to 1000
    // full Score rows every interval tick. The server scopes the "already scored" check to exactly the
    // returned page's event ids, so it stays correct at any scale.
    let mut epath = format!("/v1/events?unscored=1&limit={limit}");
    if let Some(p) = project {
        epath.push_str(&format!("&project={p}"));
    }
    // Prioritise one served version'''s traffic (M23). The server does the narrowing, for the same
    // reason it does the anti-join: filtering a page client-side would return almost nothing on a
    // canary that is a few percent of the stream.
    if let Some(t) = prompt_tag {
        epath.push_str(&format!("&prompt={t}"));
    }
    let events: Vec<LlmEvent> = get(cli, http, &epath)?;

    // Partition first (cheap, in order): eligible events keep their (event, input, output); events
    // without both input and output content are skipped. Only the eligible set is judged.
    let total = events.len();
    let mut eligible: Vec<(&LlmEvent, String, String)> = Vec::new();
    let mut skipped = 0usize;
    let mut stats = CycleStats::default();
    for ev in &events {
        match judgeable(ev) {
            // An event that already failed MAX_ATTEMPTS times in this process is not re-paid.
            Some(_) if !ledger.allows(&ev.id) => stats.capped += 1,
            Some((i, o)) => eligible.push((ev, i, o)),
            None => skipped += 1,
        }
    }

    let judged: Vec<std::result::Result<Verdict, JudgeFailure>> =
        parallel_map(eligible.len(), jobs, |i| {
            let (_, input, output) = &eligible[i];
            judge.judge(engine, input, output)
        });

    // The regression policy, resolved once per pass rather than per verdict: it is a listing of the
    // project's benchmarks, and a failing case is common enough that per-verdict resolution would
    // put a request on the hot path of every bad call. Resolved only for a project-scoped pass —
    // "which project's benchmarks" has no answer otherwise.
    let policy = match project {
        Some(p) => match regression::Policy::resolve(cli, http, p, judge.rubric_id()) {
            Ok(pol) => Some(pol).filter(|pol| !pol.is_empty()),
            // Never fatal: a scoring pass that died because a corpus was unreachable would trade the
            // verdict — the thing that was paid for — for the sample.
            Err(e) => {
                eprintln!("regression policy unavailable (continuing unmined): {e}");
                None
            }
        },
        None => None,
    };

    let mut mined = 0u32;
    // Counted, never fatal: every verdict in `judged` was already paid for, and `?` on the first
    // bad one discarded the rest of the pass — the rubric runner skips a case loudly and keeps
    // going, and so does this pass now.
    for (i, verdict) in judged.into_iter().enumerate() {
        let (ev, _, _) = &eligible[i];
        let mut v = match verdict {
            Ok(v) => v,
            Err(f) => {
                eprintln!(
                    "  ! {} skipped — judge failed: {:#}",
                    short(&ev.id),
                    f.error
                );
                stats.judge_failed += 1;
                stats.failed_spend.add(&f.spend);
                note_failure(ledger, &ev.id);
                continue;
            }
        };
        // The judge read the *stored* text, which the ingest scrub may already have rewritten. Copy
        // what the boundary did onto the verdict, so "why is this score odd" has an answer at the
        // verdict rather than only at the row.
        crate::provenance::stamp_evidence(&mut v.detail, ev);
        let score = build_score(&ev.project_id, Some(&ev.id), judge, &v);
        if let Err(e) = post(cli, http, "/v1/scores", &score) {
            eprintln!(
                "  ! {} verdict not persisted — score post failed: {e:#}",
                short(&ev.id)
            );
            stats.post_failed += 1;
            note_failure(ledger, &ev.id);
            continue;
        }
        ledger.succeeded(&ev.id);
        stats.scored += 1;
        // A failing verdict is the one artefact worth keeping from a bad call, and it used to be
        // discarded the moment the number was posted (M24). The import dedupes, so a repeat failure
        // of the same prompt appends nothing and a noisy regression cannot inflate the corpus.
        if !v.pass {
            if let Some(pol) = &policy {
                match pol.mine(cli, http, &ev.id) {
                    Ok(n) => mined += n,
                    Err(e) => eprintln!(
                        "  ! could not mine {} into a regression set: {e}",
                        short(&ev.id)
                    ),
                }
            }
        }
        println!(
            "  - {} ({}) score={:.2}/{:.0} pass={} cost={} :: {}",
            short(&ev.id),
            ev.model,
            v.value,
            v.max,
            v.pass,
            v.cost_usd
                .map(|c| format!("${c:.5}"))
                .unwrap_or_else(|| "n/a".into()),
            v.reasoning
        );
    }
    println!(
        "scored {}, skipped {skipped} (already-scored or no content) of {total} fetched",
        stats.scored
    );
    if mined > 0 {
        println!("mined {mined} failing case(s) into the project's regression set(s)");
    }
    if stats.failed_spend.tokens() > 0 || stats.failed_spend.cost_usd.is_some() {
        let (jp, jm) = parse_judge_spec(&engine.model);
        stats.price(&crate::bench::fetch_prices(cli, http), &jp, &jm);
    }
    Ok(stats)
}

/// Record a failure against the ledger and say so when it is the one that sets the item aside.
fn note_failure(ledger: &mut RetryLedger, id: &str) {
    if ledger.failed(id) {
        eprintln!(
            "  ! {} failed {MAX_ATTEMPTS} times — set aside until this process restarts",
            short(id)
        );
    }
}

/// The one predicate that decides whether an event gets judged: it has both an input and an
/// output, rendered as the text the judge reads. Everything else is skipped.
///
/// Named rather than inlined because it is a *contract* other parts of the system have to satisfy
/// — M19's relay settle event exists to satisfy it. "No content ⇒ never scored" silently excluded
/// the one LLM workload LightTrack originates for as long as nobody wrote it down.
fn judgeable(ev: &LlmEvent) -> Option<(String, String)> {
    match (ev.input.as_ref(), ev.output.as_ref()) {
        (Some(i), Some(o)) => Some((value_to_text(i), value_to_text(o))),
        _ => None,
    }
}

/// Score a single ad-hoc input/output pair.
pub(crate) fn score_text(
    cli: &Cli,
    http: &reqwest::blocking::Client,
    engine: &EngineConfig,
    judge: &Judge,
    input: &str,
    output: &str,
    project: &str,
) -> Result<()> {
    let v = judge.judge(engine, input, output).map_err(|f| f.error)?;
    let score = build_score(project, None, judge, &v);
    let stored = post(cli, http, "/v1/scores", &score)?;
    println!("posted score: {}", serde_json::to_string_pretty(&stored)?);
    Ok(())
}

fn build_score(project_id: &str, event_id: Option<&str>, judge: &Judge, v: &Verdict) -> Value {
    json!({
        "project_id": project_id,
        "event_id": event_id,
        "rubric": judge.label(),
        // The typed identity beside the label. `freeform` is not a placeholder here — an ad-hoc
        // criteria string genuinely is a freeform verdict, and saying so keeps it out of the rollups
        // that should only average verdicts judged against a stored rubric.
        "rubric_id": judge.rubric_id(),
        "kind": judge.kind().as_str(),
        "value": v.value,
        "max": v.max,
        "pass": v.pass,
        "reasoning": v.reasoning,
        "detail": v.detail,
        "scored_by": v.scored_by,
        "cost_usd": v.cost_usd,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A relay settle event as the cloud writes it, with and without the action's `report_io`.
    fn relay_event(with_content: bool) -> LlmEvent {
        let mut ev: LlmEvent = serde_json::from_value(json!({
            "project_id": "p", "provider": "anthropic", "model": "claude-code",
            "name": "relay-run", "tags": ["relay"],
            "metadata": { "action_type": "xprice/summary", "prompt_sha256": "ab" },
        }))
        .expect("event fixture");
        if with_content {
            ev.input = Some(json!("Price SKU A-1"));
            ev.output = Some(json!({ "text": "A-1 is $12" }));
        }
        ev
    }

    /// M19's whole claim, at the gate that used to refuse it: a relay run needs NO new scorer — it
    /// needed content. Without it the online scorer counts it as "no content" and skips it, which
    /// is how 100% of relay traffic went unjudged; with it the run is judged like any other call.
    #[test]
    fn a_relay_run_is_judged_once_its_action_reports_its_io() {
        assert!(
            judgeable(&relay_event(false)).is_none(),
            "an action that has not opted in stays unjudgeable, by design"
        );
        let (input, output) = judgeable(&relay_event(true)).expect("opted in ⇒ judged");
        assert_eq!(input, "Price SKU A-1");
        assert!(output.contains("A-1 is $12"), "{output}");
    }

    /// Half the pair is not a pair: judging an output against a missing prompt would produce a
    /// verdict about nothing.
    #[test]
    fn one_side_alone_is_never_enough() {
        let mut only_in = relay_event(true);
        only_in.output = None;
        assert!(judgeable(&only_in).is_none());
        let mut only_out = relay_event(true);
        only_out.input = None;
        assert!(judgeable(&only_out).is_none());
    }
}
