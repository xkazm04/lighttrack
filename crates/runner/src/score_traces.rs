//! `score-traces`: an auto-scoring policy loop that judges *whole traces* so they score themselves
//! without anyone at the keyboard.
//!
//! Each cycle walks the project's recently-*completed* traces newest-first (via the `/v1/traces`
//! keyset window from the trace-list filters), takes a stable 1/N sample (plus every error trace
//! when `--errors-always`), judges each sampled trace's **root exchange** (the root span's
//! input/output — the whole-request in/out), and posts a whole-trace score anchored to the root.
//!
//! "Completed" is approximated: traces carry no explicit end marker, so a trace counts as done once
//! its newest event is older than a settle window (`--settle-secs`, default 120s) — long enough that
//! a still-streaming request won't be judged mid-flight. The pass is **idempotent**: a trace that
//! already has a whole-trace score for this rubric is skipped, so a daemon or a cron `--once` run
//! never double-scores. The judge is unbudgeted and uses only existing endpoints.
//!
//! The settle window is a heuristic, not a guarantee, so a second line of defence sits behind it:
//! every whole-trace verdict records what it judged (`ScoreDetail::coverage`), and the trace read
//! reports a verdict whose judged content has since moved as `stale`. Such a trace is **not**
//! treated as already scored and gets a corrected verdict on the next cycle — see
//! [`trace_already_scored`] for exactly how narrow "moved" is, and why.

use std::time::Duration;

use anyhow::{bail, Result};
use lighttrack_core::time::{SecondsFormat, Timestamp};
use serde_json::{json, Value};

use lighttrack_core::TraceSummary;
use lighttrack_engine::{parse_judge_spec, EngineConfig};

use crate::cli::Cli;
use crate::cycle::{CycleStats, RetryLedger, MAX_ATTEMPTS};
use crate::http::{get, get_paged, post};
use crate::judge_spec::{Judge, JudgeFailure, Verdict};
use crate::util::{parallel_map, short, value_to_text};

/// Everything one `score-traces` invocation needs (borrows the parsed CLI strings).
pub(crate) struct Params<'a> {
    pub project: &'a str,
    pub rubric_text: Option<&'a str>,
    pub rubric_id: Option<&'a str>,
    pub sample_every: usize,
    pub errors_always: bool,
    pub settle_secs: i64,
    pub limit: usize,
    pub interval: u64,
    pub once: bool,
    pub jobs: usize,
}

/// A sampled trace whose root exchange is ready to judge.
struct Eligible {
    trace_id: String,
    input: String,
    output: String,
}

pub(crate) fn run(
    cli: &Cli,
    http: &reqwest::blocking::Client,
    engine: &EngineConfig,
    p: &Params,
) -> Result<()> {
    run_stats(cli, http, engine, p).map(|_| ())
}

/// [`run`] returning the last cycle's counts (the only one, for `--once`), so a queue job can
/// report them. A one-shot cycle that had work and scored none of it is an error; the daemon logs
/// the same condition loudly and carries on.
pub(crate) fn run_stats(
    cli: &Cli,
    http: &reqwest::blocking::Client,
    engine: &EngineConfig,
    p: &Params,
) -> Result<CycleStats> {
    let judge = Judge::resolve(cli, http, p.rubric_text, p.rubric_id)?;
    let daemon = p.interval > 0 && !p.once;
    if daemon {
        println!(
            "auto-scoring traces for '{}' every {}s (settle={}s, sample_every={}, errors_always={}, judge={})",
            p.project, p.interval, p.settle_secs, p.sample_every, p.errors_always, engine.model
        );
    }
    let mut ledger = RetryLedger::default();
    let mut last = CycleStats::default();
    loop {
        match run_cycle(cli, http, engine, p, &judge, &mut ledger) {
            Ok(st) => {
                println!("{}", st.summary());
                if st.scored_nothing_with_work() {
                    if !daemon {
                        return Err(st.failure_error());
                    }
                    eprintln!("ERROR: {}", st.failure_error());
                }
                last = st;
            }
            // A backend that doesn't serve traces (HTTP 501 `unsupported`) is not transient: every
            // future cycle fails identically. Say so once and stop, instead of logging the same
            // error every interval forever.
            Err(e) if is_unsupported(&e) => {
                bail!(
                    "this backend does not serve traces: the API answered 501 `unsupported` \
                     ({e}). score-traces needs a store with the trace surface (SQLite or \
                     Postgres); it cannot run against this one."
                )
            }
            // A daemon must survive a transient failure (API briefly down); a one-shot run propagates
            // it so a cron/scheduler step fails loudly.
            Err(e) if daemon => eprintln!("cycle error (continuing): {e}"),
            Err(e) => return Err(e),
        }
        if !daemon {
            break;
        }
        std::thread::sleep(Duration::from_secs(p.interval));
    }
    Ok(last)
}

/// Whether a cycle failed because the store has no trace surface at all — the API's 501
/// `unsupported`, which the HTTP helpers surface as `HTTP 501` in the error chain. Permanent by
/// definition, so it ends the loop rather than being retried every interval.
fn is_unsupported(e: &anyhow::Error) -> bool {
    e.chain().any(|c| c.to_string().contains("HTTP 501"))
}

/// One policy pass: sample settled traces, judge each eligible root exchange, post the scores.
fn run_cycle(
    cli: &Cli,
    http: &reqwest::blocking::Client,
    engine: &EngineConfig,
    p: &Params,
    judge: &Judge,
    ledger: &mut RetryLedger,
) -> Result<CycleStats> {
    let label = judge.label();
    let mut stats = CycleStats::default();
    // Traces whose newest event is older than the settle window count as completed.
    let cutoff = (Timestamp::now() - lighttrack_core::time::Duration::seconds(p.settle_secs))
        .to_rfc3339_opts(SecondsFormat::Nanos, true);

    // Fetch each sampled trace's detail; keep those that still need a judge (not already scored for
    // this rubric, and whose root span carries an output to judge).
    let mut eligible: Vec<Eligible> = Vec::new();
    for ts in collect_sampled(cli, http, p, &cutoff)? {
        if !ledger.allows(&ts.trace_id) {
            stats.capped += 1;
            continue;
        }
        // One unreadable trace is that trace's problem, not the cycle's: skip it, count it, go on.
        let detail: Value = match get(cli, http, &format!("/v1/traces/{}", ts.trace_id)) {
            Ok(d) => d,
            Err(e) => {
                eprintln!(
                    "  ! trace {} skipped — detail fetch failed: {e:#}",
                    short(&ts.trace_id)
                );
                stats.fetch_failed += 1;
                continue;
            }
        };
        let root = detail.pointer("/spans/0/event");
        let root_id = root
            .and_then(|e| e.get("id"))
            .and_then(Value::as_str)
            .unwrap_or("");
        let already = trace_already_scored(&detail, label, judge.rubric_id(), root_id);
        // Final gate through the same pure decision, now with the real already-scored flag.
        if !should_score(
            &ts.trace_id,
            ts.status == "error",
            p.sample_every,
            p.errors_always,
            already,
        ) {
            continue;
        }
        // The root exchange: judge the whole request's in/out. Skip a trace whose root has no output.
        let output = match root.and_then(|e| text_field(e, "output")) {
            Some(o) => o,
            None => continue,
        };
        let input = root
            .and_then(|e| text_field(e, "input"))
            .unwrap_or_default();
        eligible.push(Eligible {
            trace_id: ts.trace_id,
            input,
            output,
        });
    }

    // Judge concurrently (unbudgeted, read-only); post in fetch order so output is deterministic.
    let judged: Vec<std::result::Result<Verdict, JudgeFailure>> =
        parallel_map(eligible.len(), p.jobs, |i| {
            judge.judge(engine, &eligible[i].input, &eligible[i].output)
        });
    for (i, verdict) in judged.into_iter().enumerate() {
        let e = &eligible[i];
        // One bad verdict used to discard every other verdict this cycle had already paid for.
        let v = match verdict {
            Ok(v) => v,
            Err(f) => {
                eprintln!(
                    "  ! trace {} skipped — judge failed: {:#}",
                    short(&e.trace_id),
                    f.error
                );
                stats.judge_failed += 1;
                stats.failed_spend.add(&f.spend);
                note_failure(ledger, &e.trace_id);
                continue;
            }
        };
        let body = json!({
            "rubric": label, "value": v.value, "max": v.max, "pass": v.pass,
            "reasoning": v.reasoning, "scored_by": v.scored_by, "cost_usd": v.cost_usd,
            // The trace door stamps `kind: trace` itself (it knows whether the verdict anchors to
            // the root), but the rubric this ran under is only known here.
            "rubric_id": judge.rubric_id(),
            // The per-dimension breakdown (WP7): the trace door used to drop it, so a dimension
            // of a trace judge could never be calibrated. The server stamps coverage over it.
            "detail": v.detail,
        });
        if let Err(err) = post(
            cli,
            http,
            &format!("/v1/traces/{}/score", e.trace_id),
            &body,
        ) {
            eprintln!(
                "  ! trace {} verdict not persisted — score post failed: {err:#}",
                short(&e.trace_id)
            );
            stats.post_failed += 1;
            note_failure(ledger, &e.trace_id);
            continue;
        }
        ledger.succeeded(&e.trace_id);
        stats.scored += 1;
        println!(
            "  - trace {} score={:.2}/{:.0} pass={} :: {}",
            short(&e.trace_id),
            v.value,
            v.max,
            v.pass,
            v.reasoning.chars().take(80).collect::<String>()
        );
    }
    if stats.failed_spend.tokens() > 0 || stats.failed_spend.cost_usd.is_some() {
        let (jp, jm) = parse_judge_spec(&engine.model);
        stats.price(&crate::bench::fetch_prices(cli, http), &jp, &jm);
    }
    Ok(stats)
}

/// Record a failure against the ledger and say so when it is the one that sets the trace aside.
fn note_failure(ledger: &mut RetryLedger, id: &str) {
    if ledger.failed(id) {
        eprintln!(
            "  ! trace {} failed {MAX_ATTEMPTS} times — set aside until this process restarts",
            short(id)
        );
    }
}

/// Walk settled traces newest-ended-first through the keyset window, cheap-filtering (already-scored
/// unknown here → `false`) down to the sample. Follows `X-Next-Cursor` until `limit` traces have been
/// considered or the pages run out.
fn collect_sampled(
    cli: &Cli,
    http: &reqwest::blocking::Client,
    p: &Params,
    cutoff: &str,
) -> Result<Vec<TraceSummary>> {
    let mut out = Vec::new();
    let mut considered = 0usize;
    let mut cursor: Option<String> = None;
    let page = p.limit.clamp(1, 200);
    while considered < p.limit {
        let mut path = format!(
            "/v1/traces?project={}&until={}&limit={}",
            p.project, cutoff, page
        );
        if let Some(c) = &cursor {
            path.push_str(&format!("&cursor={c}"));
        }
        let (traces, next): (Vec<TraceSummary>, Option<String>) = get_paged(cli, http, &path)?;
        if traces.is_empty() {
            break;
        }
        for t in traces {
            if considered >= p.limit {
                break;
            }
            considered += 1;
            if should_score(
                &t.trace_id,
                t.status == "error",
                p.sample_every,
                p.errors_always,
                false,
            ) {
                out.push(t);
            }
        }
        match next {
            Some(c) => cursor = Some(c),
            None => break,
        }
    }
    Ok(out)
}

/// Is this trace already covered by a whole-trace verdict for this rubric?
///
/// A candidate verdict carries our `rubric` label anchored to the root event (the whole-trace anchor
/// `score-traces` posts to). It **covers** the trace unless the API reports it as materially stale.
///
/// "Material" is deliberately narrow, because re-scoring spends real money on an unbudgeted judge:
/// only `stale.reason == "changed"` — the judged root exchange itself differs from the one the
/// verdict fingerprinted — buys a fresh judge call. That is the case where re-judging is guaranteed
/// to send *different* text (the real root landing late, as an OTel parent span does; a streamed
/// output filling in after the settle window). A `"grown"` trace — extra spans, byte-identical root
/// exchange — would re-send an identical prompt for an identical verdict, so it is surfaced to the
/// operator on read and left alone here. A verdict with no coverage recorded (written before
/// coverage existed, or by an older API) reports no staleness and therefore still covers: the
/// pre-existing skip behaviour, never a retroactive spend.
///
/// One covering verdict is enough, so a corrected trace (stale verdict + fresh one) is not
/// re-scored again on the next cycle.
///
/// "This rubric" is the contract's **id** when the stored verdict carries one, not its name: a new
/// version of a rubric (`POST /v1/rubrics/:id/versions`) keeps the name and gets a new id, and a
/// verdict under the old version does not answer what the new one asks. Matching by name alone
/// left every new version unjudged on traces the old one had scored (`scored 0`), so a calibration
/// of the new version silently read the old verdicts. A verdict with no `rubric_id` (written
/// before verdicts cited one) still covers by name: never a retroactive spend.
fn trace_already_scored(
    detail: &Value,
    label: &str,
    rubric_id: Option<&str>,
    root_id: &str,
) -> bool {
    detail
        .get("scores")
        .and_then(Value::as_array)
        .map(|scores| {
            scores.iter().any(|s| {
                let same_contract = match (s.get("rubric_id").and_then(Value::as_str), rubric_id) {
                    (Some(stored), Some(mine)) => stored == mine,
                    _ => s.get("rubric").and_then(Value::as_str) == Some(label),
                };
                same_contract
                    && s.get("event_id").and_then(Value::as_str) == Some(root_id)
                    && !verdict_superseded(s)
            })
        })
        .unwrap_or(false)
}

/// True when the API says this verdict's judged content is no longer what the trace holds.
fn verdict_superseded(score: &Value) -> bool {
    score.pointer("/stale/reason").and_then(Value::as_str) == Some("changed")
}

/// Pull a span-event text field (`input`/`output`) as plain text, treating a missing or `null`
/// value as absent.
fn text_field(event: &Value, key: &str) -> Option<String> {
    match event.get(key) {
        Some(v) if !v.is_null() => Some(value_to_text(v)),
        _ => None,
    }
}

/// Pure sampling policy: should this trace be judged this cycle?
///
/// - An already-scored trace (for this rubric) is never re-judged → idempotent.
/// - With `errors_always`, every error trace is judged regardless of the sample rate.
/// - Otherwise the trace is in the sample iff a stable hash of its id falls in the 1/`sample_every`
///   bucket — order-independent, so the same ~1/N subset is chosen each cycle (`sample_every` ≤ 1 =
///   every trace).
pub(crate) fn should_score(
    trace_id: &str,
    is_error: bool,
    sample_every: usize,
    errors_always: bool,
    already_scored: bool,
) -> bool {
    if already_scored {
        return false;
    }
    if errors_always && is_error {
        return true;
    }
    let n = sample_every.max(1) as u64;
    fnv1a(trace_id).is_multiple_of(n)
}

/// FNV-1a 64-bit — a small, stable, dependency-free hash so the 1/N sample is reproducible across
/// processes (unlike `DefaultHasher`, whose output isn't guaranteed stable).
fn fnv1a(s: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn already_scored_traces_are_never_rejudged() {
        // Regardless of sampling/errors, an already-scored trace is skipped → repeated runs never
        // double-score.
        assert!(!should_score("t", false, 1, false, true));
        assert!(!should_score("t", true, 1, true, true));
    }

    #[test]
    fn errors_always_judges_every_error_trace() {
        // An error trace that wouldn't be in the hash sample is still judged with --errors-always...
        let big_n = 1_000_000;
        assert!(should_score("some-error-trace", true, big_n, true, false));
        // ...but a success trace outside the sample is not.
        let outside = (0..)
            .map(|i| format!("s-{i}"))
            .find(|id| !fnv1a(id).is_multiple_of(big_n as u64))
            .unwrap();
        assert!(!should_score(&outside, false, big_n, true, false));
        // And without --errors-always, an out-of-sample error trace is not judged either.
        let err_outside = (0..)
            .map(|i| format!("e-{i}"))
            .find(|id| !fnv1a(id).is_multiple_of(big_n as u64))
            .unwrap();
        assert!(!should_score(&err_outside, true, big_n, false, false));
    }

    #[test]
    fn sample_every_one_scores_all_and_is_a_stable_fraction() {
        // sample_every <= 1 → every (unscored) trace.
        for i in 0..50 {
            assert!(should_score(&format!("t-{i}"), false, 1, false, false));
            assert!(should_score(&format!("t-{i}"), false, 0, false, false));
        }
        // A coarse 1/4 sample keeps a strict subset — not none, not all — and is deterministic.
        let ids: Vec<String> = (0..400).map(|i| format!("trace-{i}")).collect();
        let picked = ids
            .iter()
            .filter(|id| should_score(id, false, 4, false, false))
            .count();
        assert!(
            picked > 0 && picked < ids.len(),
            "1/4 sample picked {picked}/400"
        );
        // Same input → same decision (stable across "cycles").
        assert_eq!(
            should_score("trace-7", false, 4, false, false),
            should_score("trace-7", false, 4, false, false)
        );
    }

    #[test]
    fn already_scored_matches_rubric_and_root_anchor() {
        let detail = json!({
            "scores": [
                { "rubric": "helpfulness", "event_id": "root-1" },
                { "rubric": "other",       "event_id": "root-1" },
                { "rubric": "helpfulness", "event_id": "child-9" }
            ]
        });
        // Whole-trace score for this rubric, anchored to the root → already scored.
        assert!(trace_already_scored(&detail, "helpfulness", None, "root-1"));
        // A per-call score with the same rubric on a *child* span does not count as whole-trace.
        assert!(!trace_already_scored(
            &detail,
            "faithfulness",
            None,
            "root-1"
        ));
        assert!(!trace_already_scored(
            &json!({}),
            "helpfulness",
            None,
            "root-1"
        ));
    }

    #[test]
    fn a_new_version_of_a_rubric_is_not_covered_by_the_old_versions_verdict() {
        let detail = json!({ "scores": [
            { "rubric": "integrity", "rubric_id": "v1-id", "event_id": "root-1" }
        ]});
        // Same name, new id (POST /v1/rubrics/:id/versions): the old verdict does not cover.
        assert!(!trace_already_scored(
            &detail,
            "integrity",
            Some("v2-id"),
            "root-1"
        ));
        // The same version does.
        assert!(trace_already_scored(
            &detail,
            "integrity",
            Some("v1-id"),
            "root-1"
        ));
        // A verdict that cites no id (written before verdicts carried one) still covers by name.
        let legacy = json!({ "scores": [{ "rubric": "integrity", "event_id": "root-1" }] });
        assert!(trace_already_scored(
            &legacy,
            "integrity",
            Some("v2-id"),
            "root-1"
        ));
    }

    #[test]
    fn only_a_changed_exchange_reopens_a_scored_trace() {
        let with_stale = |stale: Value| json!({ "scores": [{ "rubric": "helpfulness", "event_id": "root-1", "stale": stale }] });
        // The judged root exchange itself moved → the verdict no longer covers, so re-score.
        assert!(!trace_already_scored(
            &with_stale(json!({ "reason": "changed", "scored_spans": 1, "current_spans": 4 })),
            "helpfulness",
            None,
            "root-1"
        ));
        // Extra spans with the same root exchange: stale to a reader, but re-judging would re-send
        // identical text. Never spend on it.
        assert!(trace_already_scored(
            &with_stale(json!({ "reason": "grown", "scored_spans": 3, "current_spans": 9 })),
            "helpfulness",
            None,
            "root-1"
        ));
        // A verdict the API reported nothing about (no coverage recorded, or an older API) keeps the
        // pre-existing skip — we never re-spend on a guess.
        assert!(trace_already_scored(
            &json!({ "scores": [{ "rubric": "helpfulness", "event_id": "root-1" }] }),
            "helpfulness",
            None,
            "root-1"
        ));
        // A corrected trace carries both verdicts; the fresh one covers, so it is not re-scored again.
        let corrected = json!({ "scores": [
            { "rubric": "helpfulness", "event_id": "root-1",
              "stale": { "reason": "changed", "scored_spans": 1, "current_spans": 4 } },
            { "rubric": "helpfulness", "event_id": "root-1" }
        ]});
        assert!(trace_already_scored(
            &corrected,
            "helpfulness",
            None,
            "root-1"
        ));
    }

    #[test]
    fn text_field_treats_null_and_missing_as_absent() {
        let ev = json!({ "input": "hi", "output": null });
        assert_eq!(text_field(&ev, "input").as_deref(), Some("hi"));
        assert_eq!(text_field(&ev, "output"), None);
        assert_eq!(text_field(&ev, "missing"), None);
        // Non-string content is rendered as compact JSON.
        assert_eq!(
            text_field(&json!({ "input": { "q": 1 } }), "input").as_deref(),
            Some(r#"{"q":1}"#)
        );
    }
}
