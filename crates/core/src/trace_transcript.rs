//! A whole trace as one text a judge can read, and the fingerprint of what it read.
//!
//! The digest covers the transcript **before** shortening, so changing a length limit never reads
//! as "the trace changed" and never buys a second judge call for the same evidence.

use crate::trace::{Trace, TraceSpan};
use crate::LlmEvent;

/// How much transcript a prompt may carry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TranscriptOptions {
    /// Longest rendered text, in characters. The first request and the final answer always stay.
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
    let events = events_in_order(trace);
    let mut full = String::new();
    let mut has_text = false;
    for (i, e) in events.iter().enumerate() {
        full.push_str(&format!("[step {}]\n", i + 1));
        for (label, v) in [("input", &e.input), ("output", &e.output)] {
            if let Some(v) = v.as_ref().filter(|v| !v.is_null()) {
                has_text = true;
                full.push_str(&format!("{label}: {v}\n"));
            }
        }
    }
    let digest = crate::trace::fingerprint(&[full.as_str()]);
    let long = full.chars().count() > opts.max_chars;
    let text = if long {
        full.chars().take(opts.max_chars).collect()
    } else {
        full
    };
    TraceTranscript {
        text,
        steps: events.len(),
        shortened: usize::from(long),
        has_text,
        digest,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{TraceDrift, TraceEvidence};
    use serde_json::json;

    fn event(id: &str, ts: &str, output: Option<&str>) -> LlmEvent {
        let mut v = json!({ "id": id, "trace_id": "t", "model": "m", "ts": ts });
        if let Some(o) = output {
            v["output"] = json!(o);
        }
        serde_json::from_value(v).expect("event")
    }

    fn trace(events: Vec<LlmEvent>) -> Trace {
        Trace::from_events(events).expect("trace")
    }

    #[test]
    fn a_later_step_changes_a_whole_trace_verdict_and_only_grows_a_root_one() {
        let a = event("a", "2026-01-01T00:00:00Z", Some("first"));
        let b = event("b", "2026-01-01T00:00:01Z", Some("second"));
        let before = trace(vec![a.clone()]);
        let after = trace(vec![a, b]);
        let drift = |e| before.coverage_of(e).drift(&after.coverage_of(e));
        assert_eq!(drift(TraceEvidence::Root), TraceDrift::Grown);
        assert_eq!(drift(TraceEvidence::Trace), TraceDrift::Changed);
    }

    #[test]
    fn a_length_limit_shortens_the_text_and_leaves_the_digest_alone() {
        let t = trace(vec![event(
            "a",
            "2026-01-01T00:00:00Z",
            Some(&"x".repeat(500)),
        )]);
        let whole = transcript(&t, &TranscriptOptions::default());
        let cut = transcript(&t, &TranscriptOptions { max_chars: 200 });
        assert_eq!((whole.shortened, cut.shortened), (0, 1));
        assert!(cut.text.chars().count() <= 200);
        assert_eq!(whole.digest, cut.digest);
    }

    #[test]
    fn a_trace_that_stored_no_text_says_so() {
        let t = trace(vec![event("a", "2026-01-01T00:00:00Z", None)]);
        assert!(!transcript(&t, &TranscriptOptions::default()).has_text);
    }
}
