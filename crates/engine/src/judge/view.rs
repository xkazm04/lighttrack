//! What a model-judged dimension reads, for a rubric that also scores tool calls (lane 2's
//! `answer_correct`). The mechanical dimensions always read the raw case; only the prompt's
//! `expected` and `output` are projected, and only when the rubric has a `tool_call` dimension —
//! every other rubric is judged on exactly the text it always was (`judge-eval` replays unchanged).

use std::borrow::Cow;

use lighttrack_core::{DimensionKind, Rubric};

/// `(expected, output)` as the judge prompt should carry them.
pub(crate) fn judged<'a>(
    rubric: &Rubric,
    expected: Option<&'a str>,
    output: &'a str,
) -> (Option<Cow<'a, str>>, Cow<'a, str>) {
    if !rubric
        .dimensions
        .iter()
        .any(|d| d.kind == DimensionKind::ToolCall)
    {
        return (expected.map(Cow::Borrowed), Cow::Borrowed(output));
    }
    let (e, o) = lighttrack_core::judge_view(expected, output);
    (e.map(Cow::Owned), Cow::Owned(o))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn rubric(kinds: &[&str]) -> Rubric {
        let dims: Vec<_> = kinds
            .iter()
            .map(|k| {
                json!({ "key": k, "description": "d", "kind": k,
                "check": if *k == "tool_call" { json!({ "part": "name" }) } else { json!({}) } })
            })
            .collect();
        serde_json::from_value(json!({ "name": "r", "dimensions": dims })).unwrap()
    }

    #[test]
    fn only_a_tool_use_rubric_is_projected() {
        let exp = json!({ "calls": [{ "name": "a" }], "answer": "Yes." }).to_string();
        let out = r#"{"tool_calls":[{"name":"a","arguments":{}}],"answer":"Yes, done."}"#;
        let (e, o) = judged(&rubric(&["llm"]), Some(&exp), out);
        assert_eq!((e.as_deref(), o.as_ref()), (Some(exp.as_str()), out));
        let (e, o) = judged(&rubric(&["llm", "tool_call"]), Some(&exp), out);
        assert_eq!((e.as_deref(), o.as_ref()), (Some("Yes."), "Yes, done."));
    }
}
