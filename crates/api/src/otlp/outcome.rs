//! The OTLP response envelope: the per-span outcomes, folded into the spec's `partialSuccess`
//! shape plus LightTrack's additive `lighttrack` summary (see the module doc of [`super`]).

use serde::Serialize;
use serde_json::Value;

use super::proto;

#[derive(Serialize)]
pub(crate) struct OtlpResponse {
    #[serde(rename = "partialSuccess", skip_serializing_if = "Option::is_none")]
    partial_success: Option<PartialSuccess>,
    lighttrack: Summary,
}

#[derive(Serialize)]
struct PartialSuccess {
    #[serde(rename = "rejectedSpans")]
    rejected_spans: u64,
    #[serde(rename = "errorMessage")]
    error_message: String,
}

#[derive(Serialize)]
struct Summary {
    accepted: usize,
    /// Spans that never became events (not GenAI, or GenAI-shaped but unmappable).
    unmapped: usize,
    /// Mapped events an enforcing limit breach turned away.
    rejected: usize,
    /// Mapped events refused by validation or a store constraint.
    invalid: usize,
    /// Tool-call spans stored as `tool_calls` rows (never events, so never in `accepted`).
    tool_calls_accepted: usize,
    results: Vec<SpanOutcome>,
}

/// One span's outcome. `index` is the span's position in the flattened request (resourceSpans →
/// scopeSpans → spans, in order), so correlation is explicit rather than implied.
#[derive(Serialize)]
pub(super) struct SpanOutcome {
    pub(super) index: usize,
    #[serde(rename = "spanId", skip_serializing_if = "Option::is_none")]
    pub(super) span_id: Option<String>,
    /// `accepted` | `rejected` | `invalid` | `unmapped`.
    pub(super) status: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) reason: Option<String>,
    /// The stored event id (`"<traceId>-<spanId>"`) when the span was accepted.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) id: Option<String>,
    /// `tool_call` when the span was routed to the tool-call table; absent for an event.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) kind: Option<&'static str>,
}

/// Fold one chunk's per-item results into the per-span outcomes; returns how many were accepted.
/// `base` is the chunk's offset into the export's mapped events.
pub(super) fn record_chunk(
    body: &Value,
    base: usize,
    span_of_event: &[usize],
    spans: &[proto::FlatSpan<'_>],
    outcomes: &mut [Option<SpanOutcome>],
) -> usize {
    let mut accepted = 0usize;
    for item in body
        .get("results")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let k = base + item.get("index").and_then(Value::as_u64).unwrap_or(0) as usize;
        let Some(&i) = span_of_event.get(k) else {
            continue;
        };
        let status = item
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or("invalid");
        let (status, code) = match status {
            "accepted" => {
                accepted += 1;
                ("accepted", None)
            }
            "rejected" => ("rejected", str_field(item, "code")),
            _ => ("invalid", str_field(item, "code")),
        };
        outcomes[i] = Some(SpanOutcome {
            index: i,
            span_id: spans[i].span.span_id.clone(),
            status,
            code,
            reason: str_field(item, "reason"),
            id: str_field(item, "id"),
            kind: None,
        });
    }
    accepted
}

fn str_field(v: &Value, key: &str) -> Option<String> {
    v.get(key).and_then(Value::as_str).map(str::to_string)
}

/// Tally the per-span outcomes into the OTLP partial-success envelope + LightTrack summary.
pub(super) fn finish(
    accepted: usize,
    tool_calls_accepted: usize,
    results: Vec<SpanOutcome>,
) -> OtlpResponse {
    let count = |s: &str| results.iter().filter(|r| r.status == s).count();
    let (unmapped, rejected, invalid) = (count("unmapped"), count("rejected"), count("invalid"));
    let refused = unmapped + rejected + invalid;
    let partial_success = (refused > 0).then(|| PartialSuccess {
        rejected_spans: refused as u64,
        error_message: format!(
            "{refused} of {} span(s) not recorded ({unmapped} unmapped, {rejected} limit-rejected, \
             {invalid} invalid) — see the `lighttrack.results` field for per-span codes",
            results.len()
        ),
    });
    OtlpResponse {
        partial_success,
        lighttrack: Summary {
            accepted,
            unmapped,
            rejected,
            invalid,
            tool_calls_accepted,
            results,
        },
    }
}
