//! Redaction for a tool call: the event boundary's, applied unchanged.
//!
//! A tool call's `arguments` and `result` are payloads exactly like an event's `input` and
//! `output`, and must meet the same project persistence policy (`none` / `hash` / `drop`), the same
//! PII scrub, the same panic guard and the same [`lighttrack_core::RedactionStamp`]. Rather than a
//! second scrubber that could drift from the first, the call's payloads ride through
//! [`crate::redact::apply_class`] in a transient event and are written back. The vehicle is never
//! stored and never counted.

use serde_json::{json, Value};

use lighttrack_core::{LlmEvent, Redaction, ToolCall};

use crate::redact::{apply_class, Redactor};

/// Apply `policy` and the scrub to `c` in place; returns the redaction count.
pub(crate) fn redact_tool_call(r: &Redactor, c: &mut ToolCall, policy: Redaction) -> usize {
    let vehicle: Result<LlmEvent, _> = serde_json::from_value(json!({
        "id": c.id,
        "project_id": c.project_id,
        "provider": "mcp",
        "model": c.tool,
    }));
    let Ok(mut ev) = vehicle else {
        // Fail closed: a payload this boundary could not process is not stored.
        c.arguments = None;
        c.result = None;
        tracing::error!(tool_call = %c.id, "tool-call redaction vehicle failed; payloads dropped");
        return 0;
    };
    ev.input = c.arguments.take();
    ev.output = c.result.take();
    ev.error = c.error_type.take();
    ev.metadata = std::mem::replace(&mut c.metadata, Value::Null);
    let n = apply_class(r, &mut ev, policy);
    c.arguments = ev.input;
    c.result = ev.output;
    c.error_type = ev.error;
    c.metadata = ev.metadata;
    n
}

#[cfg(test)]
mod tests {
    use super::*;
    use lighttrack_core::time::Timestamp;
    use lighttrack_core::ToolCallStatus;

    fn call(args: Value) -> ToolCall {
        ToolCall {
            id: "t-s".into(),
            project_id: "p1".into(),
            trace_id: None,
            span_id: None,
            parent_span_id: None,
            ts: Timestamp::now(),
            received_at: Timestamp::now(),
            latency_ms: None,
            server: "pets".into(),
            tool: "petstore_find_pets".into(),
            mcp_method: Some("tools/call".into()),
            protocol_version: None,
            transport: None,
            status: ToolCallStatus::Error,
            error_type: Some("_OTHER".into()),
            arguments: Some(args),
            result: Some(json!({ "isError": true })),
            source: "otlp".into(),
            api_key_id: None,
            metadata: json!({ "otel": { "span_name": "tools/call petstore_find_pets" } }),
        }
    }

    #[test]
    fn the_default_scrub_masks_an_email_in_arguments_and_stamps_the_row() {
        let mut c = call(json!({ "owner": "jane@example.com", "status": "sold" }));
        let n = redact_tool_call(&Redactor::defaulted(), &mut c, Redaction::None);
        assert!(n >= 1);
        let args = c.arguments.as_ref().expect("kept").to_string();
        assert!(!args.contains("jane@example.com"), "{args}");
        assert_eq!(c.arguments.as_ref().unwrap()["status"], "sold");
        assert_eq!(c.metadata["redaction"]["scrub"], true, "{}", c.metadata);
        assert_eq!(
            c.metadata["otel"]["span_name"],
            "tools/call petstore_find_pets"
        );
        assert_eq!(
            c.error_type.as_deref(),
            Some("_OTHER"),
            "a closed vocabulary survives"
        );
    }

    #[test]
    fn a_drop_project_stores_no_payload_and_an_off_scrub_still_stamps() {
        let mut c = call(json!({ "q": "x" }));
        redact_tool_call(&Redactor::off(), &mut c, Redaction::Drop);
        assert!(c.arguments.is_none() && c.result.is_none());
        assert_eq!(c.metadata["redaction"]["scrub"], false, "{}", c.metadata);
        assert_eq!(c.metadata["redaction"]["policy"], "drop");
    }
}
