use super::*;
use serde_json::json;

fn one(input: &str) -> ChatRequest {
    ChatRequest::single(None, input, None)
}

#[test]
fn cli_aliases_resolve_to_api_model_ids() {
    assert_eq!(resolve_model("haiku"), "claude-haiku-4-5");
    assert_eq!(resolve_model("sonnet"), "claude-sonnet-5");
    assert_eq!(resolve_model("opus"), "claude-opus-5");
    // A real model id is passed through untouched.
    assert_eq!(resolve_model("claude-haiku-4-5"), "claude-haiku-4-5");
}

/// **The defect this path shipped with.** `opus@xhigh` is the DEFAULT judge spec, and with a key
/// present it came here whole: it matched no alias arm and was POSTed as `body["model"]`. An
/// effort suffix must resolve to exactly what the bare alias resolves to.
#[test]
fn an_effort_suffixed_alias_resolves_like_the_bare_alias() {
    assert_eq!(resolve_model("opus@xhigh"), resolve_model("opus"));
    assert_eq!(resolve_model("haiku@low"), "claude-haiku-4-5");
    assert_eq!(
        resolve_model("claude-opus-5@max"),
        "claude-opus-5",
        "a real id keeps its identity once the level is off it"
    );
    // A model id that merely contains an `@` is not a spec — it survives whole.
    assert_eq!(resolve_model("weird@thing"), "weird@thing");
}

/// **The wire-body guarantee.** Whatever the caller wrote, `body["model"]` is a Messages API
/// model id with no `@` in it.
#[test]
fn the_model_field_never_carries_an_effort_suffix() {
    let b = body(resolve_model("opus@xhigh"), &one("hi"), false, None).unwrap();
    assert_eq!(b["model"], json!("claude-opus-5"));
    assert!(
        !b["model"].as_str().unwrap().contains('@'),
        "{}",
        b["model"]
    );
    assert_eq!(b["max_tokens"], json!(MAX_TOKENS));
}

/// **The effort knob.** Our five levels are the API's five levels, so the body carries the level
/// verbatim under `output_config.effort` — the GA parameter — and nothing else changes.
#[test]
fn effort_travels_as_output_config_effort() {
    for level in Effort::ALL {
        let b = body("claude-opus-5", &one("hi"), false, Some(level)).unwrap();
        assert_eq!(
            b["output_config"]["effort"],
            json!(level.as_str()),
            "the level must reach the wire verbatim"
        );
        assert!(
            b.get("thinking").is_none(),
            "a budget_tokens thinking block is a 400 on every model this path resolves to"
        );
    }
    // No effort asked for: no output_config at all, so a stored matrix's request is unchanged.
    let plain = body("claude-opus-5", &one("hi"), false, None).unwrap();
    assert!(plain.get("output_config").is_none());
}

/// The top two levels get real output headroom: at `xhigh`/`max` the model's own thinking can
/// outrun a 4096 ceiling, and a verdict cut off by OUR cap is reported as
/// [`EngineError::Truncated`] — a cap of ours blamed on the model.
#[test]
fn the_top_two_levels_raise_the_output_ceiling() {
    assert_eq!(max_tokens_for(None), MAX_TOKENS);
    assert_eq!(max_tokens_for(Some(Effort::High)), MAX_TOKENS);
    assert_eq!(max_tokens_for(Some(Effort::XHigh)), MAX_TOKENS_HIGH_EFFORT);
    assert_eq!(max_tokens_for(Some(Effort::Max)), MAX_TOKENS_HIGH_EFFORT);
    let b = body("claude-opus-5", &one("hi"), false, Some(Effort::Max)).unwrap();
    assert_eq!(b["max_tokens"], json!(MAX_TOKENS_HIGH_EFFORT));
}

/// Effort must not touch the determinism surface: `temperature: 0` is still requested, so the
/// existing detect-and-retry (some models 400 on any sampling parameter) still fires and the
/// outcome is still stamped [`Determinism::BestEffort`] — never upgraded because we now think
/// harder.
#[test]
fn effort_leaves_the_determinism_request_alone() {
    let b = body("claude-opus-5", &one("hi"), true, Some(Effort::XHigh)).unwrap();
    assert_eq!(b["temperature"], json!(0.0));
    assert_eq!(b["output_config"]["effort"], json!("xhigh"));
}

#[test]
fn forced_tool_input_is_the_verdict() {
    let resp = json!({
        "content": [
            { "type": "text", "text": "ignore me" },
            { "type": "tool_use", "name": "verdict", "input": { "x": { "score": 0.4 } } }
        ]
    });
    let out = completion_text(&resp, true);
    assert!(out.contains("\"score\":0.4"), "got {out}");
}

#[test]
fn falls_back_to_text_blocks_without_a_schema() {
    let resp = json!({ "content": [
        { "type": "text", "text": "{\"x\":" },
        { "type": "text", "text": "{\"score\":0.4}}" }
    ]});
    assert_eq!(completion_text(&resp, false), "{\"x\":{\"score\":0.4}}");
    // …and when a tool was expected but the model answered in prose, text is still recovered.
    assert_eq!(completion_text(&resp, true), "{\"x\":{\"score\":0.4}}");
}

#[test]
fn empty_content_yields_empty_text() {
    assert_eq!(completion_text(&json!({}), true), "");
    assert_eq!(completion_text(&json!({ "content": [] }), false), "");
}

/// `stop_reason: "max_tokens"` with an EMPTY `content` array — a forced tool call that never
/// got far enough to emit its `tool_use` block. Distinct from a normal stop that said nothing:
/// `truncation_cap` must say `Some`, not defer to `completion_text`'s empty string.
#[test]
fn max_tokens_with_empty_content_is_a_truncation_cap() {
    let resp = json!({
        "stop_reason": "max_tokens",
        "content": [],
        "usage": { "input_tokens": 200, "output_tokens": 4096 }
    });
    assert_eq!(truncation_cap(&resp), Some(4096));
    assert_eq!(completion_text(&resp, true), "", "no tool_use block landed");
}

/// `stop_reason: "max_tokens"` with a PARTIAL text block cut off mid-object — still a
/// truncation, and the cap must be read before that fragment is ever handed to a JSON parser.
#[test]
fn max_tokens_with_partial_content_is_still_a_truncation_cap() {
    let resp = json!({
        "stop_reason": "max_tokens",
        "content": [{ "type": "text", "text": "{\"score\": 0.9, \"reasoning\": \"cut off mid" }],
        "usage": { "input_tokens": 200, "output_tokens": 4096 }
    });
    assert_eq!(truncation_cap(&resp), Some(4096));
}

/// A normal `end_turn` stop with empty content is NOT a truncation — `truncation_cap` says
/// `None`, leaving `EmptyCompletion`'s "stopped normally, said nothing" meaning untouched.
#[test]
fn a_normal_stop_with_empty_content_is_not_a_truncation_cap() {
    let resp = json!({
        "stop_reason": "end_turn",
        "content": [],
        "usage": { "input_tokens": 200, "output_tokens": 0 }
    });
    assert_eq!(truncation_cap(&resp), None);
}
