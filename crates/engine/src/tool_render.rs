//! A tool-bearing answer as candidate text: `{"tool_calls":[{"name","arguments"}],"content"}`.
//!
//! The provider's OpenAI-shaped `tool_calls` (`[{id, type, function: {name, arguments: "<json>"}}]`)
//! used to be dropped on the candidate path, leaving an empty string to judge. Rendering them into
//! one small JSON document keeps the existing contract — a candidate is text, stored in
//! `detail.candidate` — while the `tool_call` scorer reads it back structurally.

use serde_json::Value;

use lighttrack_core::{CandidateCall, CandidateCalls};

use crate::chat::ChatOutcome;

/// The candidate text for one chat answer. Text the model wrote beside its calls (or instead of
/// them, on a case where no tool fits) is kept as `content`.
pub fn render(out: &ChatOutcome) -> String {
    let tool_calls = out
        .tool_calls
        .as_ref()
        .and_then(Value::as_array)
        .map(|a| a.iter().map(call).collect())
        .unwrap_or_default();
    let content = Some(out.gen.output.trim().to_string()).filter(|c| !c.is_empty());
    CandidateCalls {
        tool_calls,
        content,
    }
    .render()
}

fn call(v: &Value) -> CandidateCall {
    let f = v.get("function").unwrap_or(v);
    let name = f
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let arguments = match f.get("arguments") {
        Some(Value::String(s)) => {
            serde_json::from_str(s).unwrap_or_else(|_| Value::String(s.clone()))
        }
        Some(v) => v.clone(),
        None => Value::Object(Default::default()),
    };
    CandidateCall::new(name, arguments)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Determinism, GenOutcome, SchemaEnforcement};
    use serde_json::json;

    fn gen(output: &str) -> GenOutcome {
        GenOutcome {
            output: output.into(),
            cost_usd: None,
            model: "m".into(),
            latency_ms: None,
            input_tokens: None,
            output_tokens: None,
            reasoning_tokens: None,
            determinism: Determinism::Exact,
            schema: SchemaEnforcement::NotRequested,
            attempts: 1,
        }
    }

    #[test]
    fn openai_tool_calls_render_with_decoded_arguments_and_text_is_kept() {
        let out = ChatOutcome {
            gen: gen(" Looking that up. "),
            tool_calls: Some(json!([{ "id": "c1", "type": "function",
                "function": { "name": "pets_find", "arguments": "{\"status\":\"sold\"}" } }])),
            finish_reason: Some("tool_calls".into()),
        };
        let v: Value = serde_json::from_str(&render(&out)).unwrap();
        assert_eq!(
            v,
            json!({ "tool_calls": [{ "name": "pets_find", "arguments": { "status": "sold" } }],
                    "content": "Looking that up." })
        );
        let none = ChatOutcome::text(gen("No tool fits."));
        let v: Value = serde_json::from_str(&render(&none)).unwrap();
        assert_eq!(v, json!({ "tool_calls": [], "content": "No tool fits." }));
    }
}
