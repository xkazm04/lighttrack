//! OTLP/HTTP **JSON** trace ingest: `POST /v1/traces`.
//!
//! The industry's default instrumentation is OpenTelemetry, and its GenAI semantic conventions
//! already describe exactly what an `LlmEvent` is. This is the second front door of the ingestion
//! contract (`docs/ARCHITECTURE.md` §4): point any OTel SDK's OTLP/HTTP exporter at the LightTrack
//! API (`OTEL_EXPORTER_OTLP_ENDPOINT=http://host:8787`, which appends `/v1/traces`) and GenAI spans
//! become events. Non-goals in this slice: **no gRPC**, no metrics/logs signals, no proxy mode.
//!
//! ## It is not a second ingest path
//! Mapping is the *only* thing this module does. The mapped events are handed to
//! [`crate::events_batch::post_batch`] — the same handler `POST /v1/events/batch` uses — so auth,
//! project scoping, validation, the project's payload-persistence policy, PII redaction, price-book
//! costing, and single-critical-section limit admission are byte-for-byte the native behavior. There
//! is no way to reach the store from here that bypasses a cap or a redaction policy.
//!
//! ## Response contract
//! HTTP **200** with the OTLP `ExportTraceServiceResponse` shape, so a stock OTel exporter parses it:
//!
//! ```json
//! { "partialSuccess": { "rejectedSpans": 2, "errorMessage": "…" },
//!   "lighttrack": { "accepted": 3, "unmapped": 1, "rejected": 1, "invalid": 0, "results": [ … ] } }
//! ```
//!
//! `partialSuccess` is omitted entirely on a clean export (the spec's success shape). `rejectedSpans`
//! counts every span that was **not** stored. The additive `lighttrack` object — which OTLP consumers
//! ignore as an unknown field — carries LightTrack's own multi-status per-item detail, in the batch
//! endpoint's taxonomy so one client branch covers both doors:
//!
//! | `code` | meaning |
//! |---|---|
//! | `not_genai` | the span carries no GenAI attributes at all — not an LLM call (OTLP-only code) |
//! | `bad_request` | GenAI-shaped but unmappable or invalid (e.g. no model attribute) |
//! | `rate_limited` | an enforcing limit breach turned it away; not stored |
//! | `conflict` | that span id already exists with a different payload |
//! | `internal` | store failure on that item; siblings still committed |
//!
//! Nothing is ever silently dropped: every span in the request appears in `results` with an outcome.
//!
//! ## MCP tool spans (mcp-forge)
//! A span carrying `gen_ai.tool.name` with `mcp.method.name = "tools/call"` or
//! `gen_ai.operation.name = "execute_tool"` is a **tool call**, not an event: it is written to the
//! `tool_calls` table by [`crate::tool_calls::ingest`] (auth, project, redaction; no limits, no
//! price), its result carries `kind: "tool_call"`, and the summary counts it in
//! `tool_calls_accepted`. An MCP client's own `tools/call` span (kind `CLIENT`) is `unmapped` /
//! `mcp_client_span`. See [`tool_span`].

mod linkage;
mod outcome;
mod proto;
mod semconv;
mod tool_span;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_tools;
#[cfg(test)]
mod tests_tools_python;

use axum::{
    extract::{Query, State},
    http::HeaderMap,
    Json,
};
use serde::Deserialize;

use crate::error::ApiError;
use crate::events::candidate::Candidate;
use crate::ingest_proximity::{Proximity, WithProximity};
use crate::shed::IngestPermit;
use crate::state::AppState;

use outcome::{finish, record_chunk, OtlpResponse, SpanOutcome};

#[derive(Deserialize)]
pub(crate) struct OtlpParams {
    /// Project for spans that don't carry a `lighttrack.project_id` attribute. Ignored when the
    /// caller presents a project API key (that key forces its own project, exactly as on
    /// `POST /v1/events`).
    project: Option<String>,
}

pub(crate) async fn post_traces(
    State(st): State<AppState>,
    headers: HeaderMap,
    held: IngestPermit,
    Query(q): Query<OtlpParams>,
    Json(req): Json<proto::ExportTraceServiceRequest>,
) -> Result<WithProximity<OtlpResponse>, ApiError> {
    let spans = proto::flatten(&req);
    let mut outcomes: Vec<Option<SpanOutcome>> = (0..spans.len()).map(|_| None).collect();
    let mut events = Vec::new();
    let mut span_of_event: Vec<usize> = Vec::new();
    let mut ts_supplied: Vec<bool> = Vec::new();
    let mut tool_calls = Vec::new();

    for (i, fs) in spans.iter().enumerate() {
        let span_id = fs.span.span_id.clone();
        match tool_span::classify(fs) {
            tool_span::ToolSpan::Call => {
                tool_calls.push((i, tool_span::map(fs, q.project.as_deref())));
                continue;
            }
            tool_span::ToolSpan::Client => {
                outcomes[i] = Some(SpanOutcome {
                    index: i,
                    span_id,
                    status: "unmapped",
                    code: Some("mcp_client_span".into()),
                    reason: Some(
                        "an MCP client's view of a tools/call; the server's span is the record"
                            .into(),
                    ),
                    id: None,
                    kind: None,
                });
                continue;
            }
            tool_span::ToolSpan::Not => {}
        }
        match semconv::map_span(fs, q.project.as_deref()) {
            Ok(ev) => {
                span_of_event.push(i);
                ts_supplied.push(semconv::start_of(fs).is_some());
                events.push(ev);
            }
            Err(rej) => {
                outcomes[i] = Some(SpanOutcome {
                    index: i,
                    span_id,
                    status: "unmapped",
                    code: Some(rej.code.to_string()),
                    reason: Some(rej.reason),
                    id: None,
                    kind: None,
                })
            }
        }
    }

    // The dropped non-GenAI spans (HTTP handlers, tools, DB calls) were often the *parents* of these
    // LLM spans. Reparenting onto the nearest ancestor that did map keeps the trace one connected tree
    // instead of N roots — see `linkage`. Done before the write so the stored event carries the link.
    linkage::reparent_past_dropped_spans(&spans, &mut events, &span_of_event);

    // Tool calls take their own write path (no limits, no price) before the events do.
    let mut tools_accepted = 0usize;
    if !tool_calls.is_empty() {
        for w in crate::tool_calls::ingest::write(&st, &headers, tool_calls).await? {
            let (status, code, reason) = match w.refused {
                None => {
                    tools_accepted += 1;
                    ("accepted", None, None)
                }
                Some((code, reason)) => ("invalid", Some(code.to_string()), Some(reason)),
            };
            outcomes[w.index] = Some(SpanOutcome {
                index: w.index,
                span_id: spans[w.index].span.span_id.clone(),
                status,
                code,
                reason,
                id: Some(w.id),
                kind: Some("tool_call"),
            });
        }
    }

    // Nothing mappable: authenticate anyway (the batch handler would have, and an unauthorized
    // caller must not learn how its payload was classified), then report the export as fully rejected.
    if events.is_empty() {
        crate::guards::authenticate(&st, &headers).await?;
        let results: Vec<SpanOutcome> = outcomes.into_iter().flatten().collect();
        return Ok(WithProximity::new(
            finish(0, tools_accepted, results),
            Proximity::default(),
        ));
    }

    // The one and only write path: the native batch handler. Its response is read back through JSON
    // rather than by destructuring a private type, which keeps this module additive.
    // The OTLP envelope is the exporter's shape, not ours, so the proximity signal cannot ride in
    // the body at all here — it is carried through unchanged from the batch door onto the response
    // headers, which is the one channel all three ingest doors share.
    let mut items: Vec<_> = events
        .into_iter()
        .zip(ts_supplied)
        .map(|(ev, ts_supplied)| Ok(Candidate { ev, ts_supplied }))
        .collect();

    // An export may carry more mapped spans than the native batch cap. Answering 400 would lose them
    // (OTel exporters treat 400 as permanent), and a partial-success reject would drop spans that are
    // perfectly valid, so the export is written in cap-sized chunks, each its own atomic batch with
    // the same per-item admission. If a later chunk fails outright the whole export gets an error
    // status and the exporter retries: the earlier chunks replay as duplicates (deterministic ids),
    // so nothing is double-counted.
    let cap = crate::events_validate::max_batch();
    let mut accepted = 0usize;
    let mut proximity = Proximity::default();
    let mut base = 0usize;
    while !items.is_empty() {
        let rest = items.split_off(cap.min(items.len()));
        let chunk = std::mem::replace(&mut items, rest);
        let n = chunk.len();
        let batch =
            crate::events_batch::ingest_items(st.clone(), headers.clone(), held.clone(), chunk)
                .await?;
        proximity.merge(&batch.proximity);
        let body = serde_json::to_value(&batch.body)
            .map_err(|e| ApiError::internal(format!("batch response encode error: {e}")))?;
        accepted += record_chunk(&body, base, &span_of_event, &spans, &mut outcomes);
        base += n;
    }

    let results: Vec<SpanOutcome> = outcomes.into_iter().flatten().collect();
    Ok(WithProximity::new(
        finish(accepted, tools_accepted, results),
        proximity,
    ))
}
