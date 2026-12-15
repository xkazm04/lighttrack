//! Lane 2's two readings of a tool-use answer: the value a result constraint points at, and the
//! text a model-judged dimension is shown.
//!
//! **The judge view.** A tool-use case's `expected` is an [`ExpectedCalls`] document and its output
//! is a [`CandidateCalls`] transcript. Shown raw, a judge asked "is the answer correct?" would read
//! two JSON documents and grade the calls a mechanical dimension already scored. So a rubric that
//! has a `tool_call` dimension shows its model-judged dimensions the reference `answer` and the
//! candidate's answer text instead. The projection happens before the judge prompt is built, so the
//! prompt, the parser and the aggregate are untouched; a rubric without a `tool_call` dimension is
//! never projected.

use serde_json::Value;

use crate::{CandidateCalls, ExpectedCalls};

/// What the judge reads when a transcript carries no answer text.
pub const NO_ANSWER: &str = "(no answer: the model ended without replying to the user)";

/// The value at `pointer` in a call's result. A result that is a JSON document encoded as text (a
/// tool that answered with text only) is decoded first, so `/name` reaches into it.
pub fn result_at<'a>(
    result: &'a Value,
    pointer: &str,
    decoded: &'a mut Option<Value>,
) -> Option<&'a Value> {
    if let Value::String(s) = result {
        if !pointer.is_empty() {
            *decoded = serde_json::from_str::<Value>(s).ok();
            return decoded.as_ref().and_then(|v| v.pointer(pointer));
        }
    }
    result.pointer(pointer)
}

/// `(expected, output)` as a model-judged dimension of a tool-use rubric sees them: the reference
/// `answer` (absent → `None`, the judge's reference-free mode) and the candidate's answer text.
/// Either side that does not parse as its tool-use shape is passed through unchanged, so a
/// malformed case is judged on what it actually holds.
pub fn judge_view(expected: Option<&str>, output: &str) -> (Option<String>, String) {
    let exp = match expected {
        Some(e) => match ExpectedCalls::parse(e) {
            Ok(x) => x.answer,
            Err(_) => Some(e.to_string()),
        },
        None => None,
    };
    let out = match CandidateCalls::parse(output) {
        Ok(c) => c
            .content
            .filter(|t| !t.trim().is_empty())
            .unwrap_or_else(|| NO_ANSWER.to_string()),
        Err(_) => output.to_string(),
    };
    (exp, out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_judge_reads_the_answers_not_the_documents() {
        let exp =
            json!({ "calls": [{ "name": "get" }], "answer": "Rex is available." }).to_string();
        let out = r#"{"tool_calls":[{"name":"get","arguments":{},"result":{"s":"x"}}],"answer":"Rex is."}"#;
        assert_eq!(
            judge_view(Some(&exp), out),
            (Some("Rex is available.".into()), "Rex is.".into())
        );
        // No reference answer: reference-free. No answer text: said so, never an empty string.
        let bare = json!({ "calls": [] }).to_string();
        assert_eq!(
            judge_view(Some(&bare), r#"{"tool_calls":[]}"#),
            (None, NO_ANSWER.into())
        );
        // Not tool-use shaped: passed through as written.
        assert_eq!(
            judge_view(Some("Paris"), "It is Paris."),
            (Some("Paris".into()), "It is Paris.".into())
        );
    }

    #[test]
    fn a_pointer_reaches_into_a_text_result() {
        let mut d = None;
        let doc = json!({ "pet": { "name": "Rex" } });
        assert_eq!(result_at(&doc, "/pet/name", &mut d), Some(&json!("Rex")));
        let text = Value::String(doc.to_string());
        let mut d = None;
        assert_eq!(result_at(&text, "/pet/name", &mut d), Some(&json!("Rex")));
        let mut d = None;
        assert_eq!(result_at(&text, "", &mut d), Some(&text));
        let mut d = None;
        assert_eq!(result_at(&json!("plain"), "/x", &mut d), None);
    }
}
