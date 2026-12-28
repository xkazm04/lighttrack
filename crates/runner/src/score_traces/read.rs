//! Reading a window of traces for a staged cycle: what the judge would be handed, what the
//! screener is handed, and the facts the rules look at.

use lighttrack_core::{activity, transcript, Trace, TraceEvidence, TranscriptOptions};
use serde_json::Value;

use super::rules::Facts;
use super::window::{collect_sampled, settle_cutoff, should_score, text_field, trace_covered};
use super::Params;
use crate::cli::Cli;
use crate::cycle::{CycleStats, RetryLedger};
use crate::http::get;
use crate::judge_spec::Judge;
use crate::util::{parallel_map, short};

/// What stands where a single exchange has its request. The run itself is the answer under review:
/// it opens with the request, so repeating that here would only be paid for twice.
const WHOLE_RUN_NOTE: &str = "(The request is the first user message of the run below. The \
assistant output is the whole run: every step, oldest first, with tool calls and their results. \
Text between '[...' and '...]' marks where something was cut for length; it was not missing from \
the run.)";

/// How much of a trace a model screener reads: a look has to stay much cheaper than a verdict.
const SCREEN_CHARS: usize = 24_000;

/// One settled trace with something to judge.
pub(super) struct Read {
    pub(super) trace_id: String,
    pub(super) is_error: bool,
    /// The stable sample chose it, rather than `--errors-always` alone.
    pub(super) in_sample: bool,
    /// Covered by a verdict that still holds.
    pub(super) judged: bool,
    pub(super) digest: String,
    pub(super) facts: Facts,
    pub(super) input: String,
    pub(super) output: String,
    pub(super) shortened: bool,
    /// Empty unless a model screens.
    pub(super) screen_text: String,
}

#[derive(Default)]
pub(super) struct Window {
    pub(super) traces: Vec<Read>,
    pub(super) no_text: usize,
}

pub(super) fn read_window(
    cli: &Cli,
    http: &reqwest::blocking::Client,
    p: &Params,
    judge: &Judge,
    ledger: &RetryLedger,
    for_model_screen: bool,
    stats: &mut CycleStats,
) -> anyhow::Result<Window> {
    let mut due = collect_sampled(cli, http, p, &settle_cutoff(p.settle_secs))?;
    let considered = due.len();
    due.retain(|t| ledger.allows(&t.trace_id));
    stats.capped += considered - due.len();

    let details = parallel_map(due.len(), p.jobs, |i| -> anyhow::Result<Option<Read>> {
        let detail: Value = get(cli, http, &format!("/v1/traces/{}", due[i].trace_id))?;
        let is_error = due[i].status == "error";
        read_one(
            &due[i].trace_id,
            is_error,
            detail,
            p,
            judge,
            for_model_screen,
        )
    });
    let mut window = Window::default();
    for (t, read) in due.iter().zip(details) {
        match read {
            Ok(Some(r)) => window.traces.push(r),
            Ok(None) => window.no_text += 1,
            Err(e) => {
                eprintln!(
                    "  ! trace {} skipped — detail fetch failed: {e:#}",
                    short(&t.trace_id)
                );
                stats.fetch_failed += 1;
            }
        }
    }
    Ok(window)
}

/// `None` when the trace stored nothing this evidence could be read from.
fn read_one(
    trace_id: &str,
    is_error: bool,
    detail: Value,
    p: &Params,
    judge: &Judge,
    for_model_screen: bool,
) -> anyhow::Result<Option<Read>> {
    let root = detail.pointer("/spans/0/event");
    let root_id = root
        .and_then(|e| e.get("id"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let judged = trace_covered(
        &detail,
        judge.label(),
        judge.rubric_id(),
        root_id,
        p.evidence,
    );
    let exchange = root.map(|e| (text_field(e, "input"), text_field(e, "output")));
    let trace: Trace = serde_json::from_value(detail)?;
    let seen = activity(&trace);
    let (input, output, shortened) = match p.evidence {
        TraceEvidence::Trace if seen.has_text => {
            let t = transcript(&trace, &TranscriptOptions::default());
            (WHOLE_RUN_NOTE.to_string(), t.text, t.shortened > 0)
        }
        TraceEvidence::Trace => return Ok(None),
        TraceEvidence::Root => match exchange {
            Some((input, Some(output))) => (input.unwrap_or_default(), output, false),
            _ => return Ok(None),
        },
    };
    let screen_text = if for_model_screen {
        let short = TranscriptOptions {
            max_chars: SCREEN_CHARS,
        };
        transcript(&trace, &short).text
    } else {
        String::new()
    };
    Ok(Some(Read {
        trace_id: trace_id.to_string(),
        is_error,
        in_sample: should_score(trace_id, false, p.sample_every, false, false),
        judged,
        facts: Facts::of(&trace, &seen),
        digest: seen.digest,
        input,
        output,
        shortened,
        screen_text,
    }))
}
