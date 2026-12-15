//! The **bare Anthropic Messages API** judge path.
//!
//! The default judge provider is `anthropic`, which until now always meant the `claude -p`
//! subprocess. That path exposes no sampling knobs, so out of the box "agreement" partly measured
//! sampling noise — and every call re-pays for the CLI's auto-loaded context (see `DECISIONS.md`
//! D9: ~40k tokens of CLAUDE.md/skills/MCP, billed as cache creation, $0.02–0.10 per judge call
//! regardless of payload size).
//!
//! When `ANTHROPIC_API_KEY` is set we call `POST /v1/messages` directly instead: no auto-loaded
//! context, `temperature: 0` requested, and structured output enforced by a **forced tool call**
//! (the model must emit `verdict` with our schema as its `input_schema`), which is stricter than
//! parsing JSON out of prose. The CLI remains the fallback when no key is set, because subscription
//! users authenticate through its OAuth and have no key to give us.
//!
//! Two honest residuals, both stamped on the outcome as [`Determinism::BestEffort`]:
//! - **The Anthropic API exposes no `seed`.** `temperature: 0` is the only sampling control there
//!   is, so a verdict is reproducible by convention, not by contract (OpenAI and Gemini take both).
//! - **Some model/parameter combinations reject `temperature`** (a 400). We detect that response and
//!   retry once without it rather than hard-failing or silently dropping the schema. The trigger is
//!   the API's answer, never a hard-coded model list.
//!
//! Reasoning effort is `output_config.effort`, whose five levels are exactly ours, so a target
//! declaring `@xhigh` gets `xhigh` and nothing is collapsed or invented. It is deliberately *not*
//! `thinking: {type: "enabled", budget_tokens: N}`: that shape is rejected with a 400 by every model
//! [`resolve_model`] can produce, so it would be a request that never succeeds.
//!
//! Caller tools take this path too, translated in [`crate::anthropic_tools`]. They and the forced
//! `verdict` tool cannot share a request, so a schema beside tools is refused ([`check_tools`]).

use std::time::Instant;

use serde_json::Value;

use lighttrack_core::{split_effort, Effort};

use crate::chat::{ChatOutcome, ChatRequest};
use crate::{anthropic_tools, Determinism, EngineError, GenOutcome, Result};

/// Env var that switches the `anthropic` provider onto this path.
pub(crate) const API_KEY_ENV: &str = "ANTHROPIC_API_KEY";
/// Pinned wire version — the Messages API requires it on every request.
const API_VERSION: &str = "2023-06-01";
/// Output ceiling for a judge verdict. A verdict is a small JSON object; this is generous headroom,
/// not a target.
const MAX_TOKENS: u64 = 4096;
/// Output ceiling once `effort` reaches `xhigh` or `max`. Anthropic's own migration guidance is
/// explicit that those two levels need `max_tokens >= 64000` or the response truncates mid-thought:
/// the cap governs thinking *and* answer, and at the top two levels the thinking alone can outrun
/// 4096. Still a ceiling, not a target — a verdict stays a small object — but a ceiling set where
/// the model can reach a normal stop instead of being cut off by ours.
const MAX_TOKENS_HIGH_EFFORT: u64 = 64_000;
/// Output ceiling for a **candidate** generation — the output being judged, not a verdict. Sized for
/// real answers (long-form text, code, a tool-using reply): 4x the judge ceiling, still well under the
/// 64k thinking tier. A candidate that needs more reports [`EngineError::Truncated`]; nothing here
/// retries it with a bigger cap, because a silently re-run call would hide that the cap decided the
/// answer. At `xhigh`/`max` the thinking tier applies to candidates exactly as it does to judges.
pub(crate) const CANDIDATE_MAX_TOKENS: u64 = 16_384;
/// The forced tool the judge answers through when a schema is supplied.
const VERDICT_TOOL: &str = "verdict";

/// The `POST /v1/messages` URL. Overridable (`LIGHTTRACK_ANTHROPIC_BASE`) like every other
/// provider origin, so the wire-level suite can point the real call path at a local stub.
fn messages_url() -> String {
    format!(
        "{}/v1/messages",
        crate::providers::api_base("LIGHTTRACK_ANTHROPIC_BASE", "https://api.anthropic.com")
    )
}

/// True when the bare API path is available (a key is present in the environment).
pub(crate) fn available() -> bool {
    std::env::var(API_KEY_ENV).is_ok_and(|k| !k.trim().is_empty())
}

/// Resolve a CLI-style model alias to a Messages API model id. The `claude -p` aliases (`haiku`,
/// `sonnet`, `opus`) don't exist on the API, so a judge spec written for the CLI would 404 here.
/// Anything already looking like a model id passes through untouched.
///
/// Any `@effort` suffix is stripped **first**. The dispatch in `providers::generate_once` already
/// splits it, and this is the belt to that braces: `resolve_model` is the last thing standing
/// between a judge spec and `body["model"]`, and the default spec is `opus@xhigh` — the string that
/// used to arrive here whole, miss every alias arm, and be POSTed as a model id.
fn resolve_model(model: &str) -> &str {
    match split_effort(model).0 {
        "haiku" => "claude-haiku-4-5",
        "sonnet" => "claude-sonnet-5",
        "opus" => "claude-opus-5",
        other => other,
    }
}

/// Generate one completion through the bare Messages API.
pub(crate) fn generate(
    model: &str,
    req: &ChatRequest,
    deterministic: bool,
    effort: Option<Effort>,
) -> Result<ChatOutcome> {
    let resolved = resolve_model(model);
    let key = std::env::var(API_KEY_ENV).map_err(|_| {
        crate::providers::missing_credential(&format!("no Anthropic API key (set {API_KEY_ENV})"))
    })?;

    match send(&key, resolved, model, req, deterministic, effort) {
        // Some model/parameter combinations answer a `temperature` with a 400 (extended-thinking
        // configurations in particular). Detect it from the response rather than from a model
        // allowlist. Retry once *keeping the schema* — dropping to a schema-less prose call here
        // would trade a determinism residual for a structured-output regression.
        Err(EngineError::BadRequest { status, body, .. })
            if deterministic && body.contains("temperature") =>
        {
            eprintln!(
                "[judge] anthropic model '{resolved}' rejects temperature (HTTP {status}); \
                 retrying without it — determinism is best-effort for this run"
            );
            send(&key, resolved, model, req, false, effort)
        }
        other => other,
    }
}

/// The output ceiling for a call at `effort`. See [`MAX_TOKENS_HIGH_EFFORT`] — the top two levels
/// need real headroom or the model's own thinking hits *our* cap and the verdict is reported as
/// [`EngineError::Truncated`] when nothing was wrong with the model.
pub(crate) fn max_tokens_for(effort: Option<Effort>) -> u64 {
    match effort {
        Some(Effort::XHigh) | Some(Effort::Max) => MAX_TOKENS_HIGH_EFFORT,
        _ => MAX_TOKENS,
    }
}

/// The ceiling a candidate generation carries at `effort`: [`CANDIDATE_MAX_TOKENS`], or the thinking
/// tier at the top two levels. Judge calls never come through here — they send no explicit ceiling
/// and keep [`max_tokens_for`].
pub(crate) fn candidate_max_tokens_for(effort: Option<Effort>) -> u64 {
    match effort {
        Some(Effort::XHigh) | Some(Effort::Max) => MAX_TOKENS_HIGH_EFFORT,
        _ => CANDIDATE_MAX_TOKENS,
    }
}

/// `Err` when this API cannot carry the request's tools or tool history, found by translating it.
pub(crate) fn check_tools(req: &ChatRequest) -> Result<()> {
    let why = if !req.has_tools() {
        "a conversation with tool calls or tool results must send the same `tools` list on every turn"
    } else if req.schema.is_some() {
        "a JSON schema is answered through a forced tool call here, so it cannot be combined with \
         caller tools; ask for one or the other"
    } else {
        req.tools.as_ref().map(anthropic_tools::tools).transpose()?;
        let choice = req.tool_choice.as_ref();
        choice.map(anthropic_tools::tool_choice).transpose()?;
        return req.anthropic_messages().map(|_| ());
    };
    Err(EngineError::Other(format!("the anthropic adapter: {why}")))
}

/// The `POST /v1/messages` request body. `resolved` is a real Messages API model id — the caller
/// has already run it through [`resolve_model`], so no alias and no `@effort` suffix reaches
/// `body["model"]`.
///
/// Effort is `output_config.effort`, and our five levels ARE the API's five levels (`low` … `max`),
/// so the mapping is the identity — no invented rung, nothing collapsed. Note what this is *not*:
/// `thinking: {type: "enabled", budget_tokens: N}` is rejected with a 400 by every model
/// [`resolve_model`] produces (Opus 5 / Sonnet 5 / Haiku 4.5's siblings), so a token budget would
/// have been a request that never succeeds. `output_config` is GA and takes no beta header.
fn body(
    resolved: &str,
    req: &ChatRequest,
    deterministic: bool,
    effort: Option<Effort>,
) -> Result<Value> {
    let mut body = serde_json::json!({
        "model": resolved,
        "max_tokens": req.max_tokens.unwrap_or_else(|| max_tokens_for(effort)),
        "messages": req.anthropic_messages()?,
    });
    if let Some(level) = effort {
        body["output_config"] = serde_json::json!({ "effort": level.as_str() });
    }
    if let Some(sys) = &req.system {
        body["system"] = serde_json::json!(sys);
    }
    if req.needs_tools() {
        check_tools(req)?;
        if let Some(t) = &req.tools {
            body["tools"] = anthropic_tools::tools(t)?;
        }
        if let Some(c) = &req.tool_choice {
            body["tool_choice"] = anthropic_tools::tool_choice(c)?;
        }
    } else if let Some(sc) = &req.schema {
        // Forced tool use is the API's strictest structured-output shape: the model cannot answer
        // in prose, and `tool_use.input` comes back as an object rather than text to re-parse.
        body["tools"] = serde_json::json!([{
            "name": VERDICT_TOOL,
            "description": "Return the evaluation verdict.",
            "input_schema": sc,
        }]);
        body["tool_choice"] = serde_json::json!({ "type": "tool", "name": VERDICT_TOOL });
    }
    if deterministic {
        // The Anthropic API has no `seed`; temperature is the whole sampling surface here.
        body["temperature"] = serde_json::json!(0.0);
    }
    Ok(body)
}

fn send(
    key: &str,
    resolved: &str,
    requested: &str,
    req: &ChatRequest,
    deterministic: bool,
    effort: Option<Effort>,
) -> Result<ChatOutcome> {
    let body = body(resolved, req, deterministic, effort)?;

    let started = Instant::now();
    let resp = crate::providers::http_client()?
        .post(messages_url())
        .header("x-api-key", key)
        .header("anthropic-version", API_VERSION)
        // Per-call, because `max_tokens_for` just handed this request a 64k ceiling at the top two
        // effort levels and the shared client's 120s was measured against default-effort calls.
        .timeout(crate::providers::request_timeout(effort))
        .json(&body)
        .send()
        .map_err(|e| crate::providers::send_error("anthropic", e))?;
    let latency_ms = Some(started.elapsed().as_millis() as u64);
    let status = resp.status();
    // Cloned before `read_bounded` consumes the response: a 429's stated schedule is in here.
    let headers = resp.headers().clone();
    let text = crate::providers::read_bounded(resp, "anthropic")?;
    if !status.is_success() {
        return Err(crate::providers::http_error(
            "anthropic",
            status,
            &headers,
            text,
        ));
    }
    let v: Value = serde_json::from_str(&text)?;
    let usage = v.get("usage");
    // Read the stop condition BEFORE the payload is interpreted: a body cut off by `max_tokens`
    // must never be salvaged into a fragment (empty or not) and read as the model's own doing.
    if let Some(cap) = truncation_cap(&v) {
        // The Messages API's `usage` carries no reasoning/answer split, so that field stays `None`
        // here — an honest gap, not a guess.
        return Err(EngineError::Truncated {
            who: "anthropic".into(),
            cap,
            reasoning_tokens: None,
        });
    }
    let output = completion_text(&v, req.schema.is_some());
    // Read only when the caller gave tools: the forced `verdict` call is an answer, not a request.
    let (tool_calls, finish_reason) = if req.has_tools() {
        (
            anthropic_tools::tool_calls(&v),
            anthropic_tools::finish_reason(&v),
        )
    } else {
        (None, None)
    };
    if output.is_empty() && tool_calls.is_none() {
        return Err(EngineError::EmptyCompletion {
            who: "anthropic".into(),
        });
    }
    let gen = GenOutcome {
        attempts: 1,
        output,
        // The Messages API returns no dollar cost; the caller prices it from the DB price book.
        cost_usd: None,
        model: v
            .get("model")
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| requested.to_string()),
        latency_ms,
        input_tokens: usage
            .and_then(|u| u.get("input_tokens"))
            .and_then(Value::as_u64),
        output_tokens: usage
            .and_then(|u| u.get("output_tokens"))
            .and_then(Value::as_u64),
        // `usage` has no thinking/answer split; thinking is inside `output_tokens`.
        reasoning_tokens: None,
        // Temperature-pinned, but Anthropic exposes no seed — reproducible by convention only.
        determinism: Determinism::BestEffort,
        // A schema rode as the forced `verdict` tool, so the model could not answer outside it.
        schema: crate::providers::schema_state(req.schema.as_ref()),
    };
    Ok(ChatOutcome {
        gen,
        tool_calls,
        finish_reason,
    })
}

/// The token cap that applied, when a Messages API response was cut off by `stop_reason:
/// "max_tokens"` — read back from `usage.output_tokens`, which is exactly that cap by construction.
/// `None` on any other stop reason (including a response with no `stop_reason` at all).
fn truncation_cap(v: &Value) -> Option<u64> {
    if v.get("stop_reason").and_then(Value::as_str) != Some("max_tokens") {
        return None;
    }
    Some(
        v.pointer("/usage/output_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0),
    )
}

/// Pull the verdict out of a Messages response: the forced tool call's `input` (serialized, so the
/// existing JSON extraction sees clean JSON), else the concatenated text blocks.
fn completion_text(v: &Value, expect_tool: bool) -> String {
    let blocks = v.get("content").and_then(Value::as_array);
    if expect_tool {
        if let Some(input) = blocks.and_then(|bs| {
            bs.iter()
                .find(|b| b.get("type").and_then(Value::as_str) == Some("tool_use"))
                .and_then(|b| b.get("input"))
        }) {
            return input.to_string();
        }
    }
    blocks
        .map(|bs| {
            bs.iter()
                .filter(|b| b.get("type").and_then(Value::as_str) == Some("text"))
                .filter_map(|b| b.get("text").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join("")
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests;
