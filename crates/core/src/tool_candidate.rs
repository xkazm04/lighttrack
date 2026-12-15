//! What a tool-bearing candidate called, and — for a lane-2 harness, which runs the calls — what
//! each call returned.
//!
//! Lane 1 (a model offered the catalog) renders `{"tool_calls":[{"name","arguments"}],"content"}`.
//! Lane 2 (an `/eval` harness that executes the calls against the server) answers
//! `{"tool_calls":[{"name","arguments","result"?,"is_error"?,"intent"?}],"answer"}`. Both parse into
//! [`CandidateCalls`]; `answer` is read as `content`, so one scorer serves both lanes.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// One call a candidate made.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CandidateCall {
    pub name: String,
    #[serde(default)]
    pub arguments: Value,
    /// Lane 2: what the executed call returned (its `structuredContent`, else its text parsed as
    /// JSON, else the text). Absent when the call was not executed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    /// Lane 2: the executed call returned an error result (`isError`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_error: bool,
    /// Lane 2: the call was recorded and **not** executed (a destructive tool, or a write outside a
    /// sandbox). It is scored on name and arguments; it has no result.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub intent: bool,
}

impl CandidateCall {
    /// A call with a name and arguments only (lane 1).
    pub fn new(name: impl Into<String>, arguments: Value) -> CandidateCall {
        CandidateCall {
            name: name.into(),
            arguments,
            ..CandidateCall::default()
        }
    }
}

/// A rendered tool-bearing candidate: the calls, plus any text the model wrote beside them (lane
/// 1's `content`, lane 2's final `answer`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CandidateCalls {
    #[serde(default)]
    pub tool_calls: Vec<CandidateCall>,
    #[serde(default, alias = "answer", skip_serializing_if = "Option::is_none")]
    pub content: Option<String>,
}

impl CandidateCalls {
    /// Parse a stored candidate. Arguments given as a JSON *string* (OpenAI's wire form) are
    /// decoded; an undecodable string stays a string, which no object constraint will match.
    pub fn parse(text: &str) -> Result<CandidateCalls, String> {
        let mut c: CandidateCalls = serde_json::from_str(text.trim())
            .map_err(|e| format!("the candidate is not a rendered tool-call answer ({e})"))?;
        for call in &mut c.tool_calls {
            if let Value::String(s) = &call.arguments {
                if let Ok(v) = serde_json::from_str::<Value>(s) {
                    call.arguments = v;
                }
            }
            if call.arguments.is_null() {
                call.arguments = Value::Object(Default::default());
            }
        }
        Ok(c)
    }

    /// The compact text stored as the candidate.
    pub fn render(&self) -> String {
        serde_json::to_string(self).unwrap_or_else(|_| "{\"tool_calls\":[]}".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_candidate_decodes_string_arguments() {
        let c = CandidateCalls::parse(
            r#"{"tool_calls":[{"name":"a","arguments":"{\"x\":1}"},{"name":"b"}],"content":"ok"}"#,
        )
        .unwrap();
        assert_eq!(c.tool_calls[0].arguments, json!({ "x": 1 }));
        assert_eq!(c.tool_calls[1].arguments, json!({}));
        let back = CandidateCalls::parse(&c.render()).unwrap();
        assert_eq!(back, c);
    }

    #[test]
    fn a_harness_transcript_reads_answer_as_content_and_keeps_lane_one_bytes() {
        let c = CandidateCalls::parse(
            r#"{"tool_calls":[{"name":"get","arguments":{"id":1},"result":{"name":"Rex"}},
                {"name":"del","arguments":{"id":1},"intent":true},
                {"name":"bad","arguments":{},"result":"boom","is_error":true}],
                "answer":"Rex"}"#,
        )
        .unwrap();
        assert_eq!(c.content.as_deref(), Some("Rex"));
        assert_eq!(c.tool_calls[0].result, Some(json!({ "name": "Rex" })));
        assert!(c.tool_calls[1].intent && c.tool_calls[1].result.is_none());
        assert!(c.tool_calls[2].is_error);
        // A lane-1 call renders exactly as before the lane-2 fields existed.
        let one = CandidateCalls {
            tool_calls: vec![CandidateCall::new("a", json!({ "x": 1 }))],
            content: None,
        };
        assert_eq!(
            one.render(),
            r#"{"tool_calls":[{"name":"a","arguments":{"x":1}}]}"#
        );
    }
}
