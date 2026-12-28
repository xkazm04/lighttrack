//! A whole trace as one text a judge can read, and the fingerprint of what it read.
//!
//! In an agent trace each call's input repeats the conversation so far, so printing every input in
//! full grows with the square of the number of steps. A step therefore prints only what has not
//! been shown yet. Tool arguments and results are read from those messages: the trace's
//! `tool_calls` rows carry neither.
//!
//! The digest covers the transcript **before** shortening, so changing a length limit never reads
//! as "the trace changed" and never buys a second judge call for the same evidence. Changing what
//! is *printed* does: every whole-trace verdict then reads as formed over different evidence.

mod entries;
mod render;
mod shapes;
mod shorten;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_shapes;

use crate::trace::{Trace, TraceSpan};
use crate::LlmEvent;
use render::Rendering;

/// How much transcript a prompt may carry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TranscriptOptions {
    /// Longest rendered text, in characters. The first request and the final answer stay whole
    /// while the two of them fit.
    pub max_chars: usize,
}

impl Default for TranscriptOptions {
    fn default() -> Self {
        TranscriptOptions { max_chars: 60_000 }
    }
}

/// A rendered trace.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TraceTranscript {
    /// One `[step N]` heading per span, where `N` is its position in [`events_in_order`], from 1.
    pub text: String,
    /// Model calls rendered, in time order.
    pub steps: usize,
    /// Parts cut to fit `max_chars`. Each cut is marked where it happened in `text`.
    pub shortened: usize,
    /// False when no span stored any input or output: there is nothing to judge, which is a
    /// different answer from "nothing was wrong".
    pub has_text: bool,
    pub digest: String,
}

/// What a rule can check about a trace without a model, read from the same rendering a judge gets.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TraceActivity {
    pub digest: String,
    pub has_text: bool,
    /// Length of the transcript before shortening, in characters.
    pub chars: usize,
    /// Every tool call the steps asked for, as `name(arguments)`, in order.
    pub tool_requests: Vec<String>,
    /// Outputs were stored for this trace, and the last step's holds no text.
    pub no_final_answer: bool,
    /// The last answer stopped at its length limit, by the provider's own account.
    pub answer_cut_off: bool,
}

/// Every span's event, oldest first.
pub fn events_in_order(trace: &Trace) -> Vec<&LlmEvent> {
    fn walk<'a>(spans: &'a [TraceSpan], out: &mut Vec<&'a LlmEvent>) {
        for s in spans {
            out.push(&s.event);
            walk(&s.children, out);
        }
    }
    let mut out = Vec::new();
    walk(&trace.spans, &mut out);
    out.sort_by(|a, b| a.ts.cmp(&b.ts).then_with(|| a.id.cmp(&b.id)));
    out
}

/// Render `trace` for a judge.
pub fn transcript(trace: &Trace, opts: &TranscriptOptions) -> TraceTranscript {
    let r = Rendering::of(trace);
    // Said in the text and left out of the digest: the spans that were read did not change.
    let clipped = if trace.spans_truncated {
        format!(
            "[the last {} steps of this trace were not loaded]\n",
            trace.spans_total.saturating_sub(trace.spans_logged)
        )
    } else {
        String::new()
    };
    let room = opts.max_chars.saturating_sub(clipped.chars().count());
    let (mut text, shortened) = shorten::fit(&r.parts, room);
    text.push_str(&clipped);
    TraceTranscript {
        text,
        steps: r.steps,
        shortened,
        has_text: r.has_text,
        digest: r.digest(),
    }
}

/// The facts [`TraceActivity`] names.
pub fn activity(trace: &Trace) -> TraceActivity {
    let r = Rendering::of(trace);
    // The last step that is not merely the wrapper of others, or a wrapper that did answer.
    let last = r.finish_order.iter().rev().find(|f| f.answered || f.leaf);
    TraceActivity {
        digest: r.digest(),
        has_text: r.has_text,
        chars: shorten::whole(&r.parts).chars().count(),
        // A clipped read holds the oldest spans, so its last one is not the trace's last.
        no_final_answer: !trace.spans_truncated
            && r.finish_order.iter().any(|f| f.answered)
            && last.is_some_and(|f| !f.has_answer_text),
        answer_cut_off: !trace.spans_truncated && last.is_some_and(|f| f.cut_off),
        tool_requests: r.tool_requests,
    }
}
