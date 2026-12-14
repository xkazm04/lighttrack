//! Candidate generation: the output being *judged*, as opposed to a judge's verdict.
//!
//! The two have different size contracts. A verdict is a small JSON object and keeps the judge's
//! 4096-token ceiling; a candidate is a real answer and was getting that same ceiling by accident,
//! so a long-form or code answer on the bare Anthropic API was cut off and reported as `Truncated`.
//! Only that path *needs* an explicit ceiling (the Messages API requires `max_tokens`); the other
//! adapters send none unless the caller asks, so a candidate there is unchanged.

use serde_json::{json, Value};

use lighttrack_core::{split_effort, ToolCatalog};

use crate::chat::{supports_tools, ChatRequest};
use crate::{anthropic_api, providers, EngineConfig, EngineError, GenOutcome, Result};

/// The output ceiling a candidate request to `provider`/`model` should carry, or `None` when the
/// path has no mandatory ceiling (every adapter but the bare Anthropic API, and both CLIs).
pub(crate) fn candidate_ceiling(provider: &str, model: &str) -> Option<u64> {
    ceiling_on(provider, model, anthropic_api::available())
}

fn ceiling_on(provider: &str, model: &str, api_key: bool) -> Option<u64> {
    // The same routing `wire_output_ceiling` mirrors: OpenRouter and Codex are matched on id first.
    providers::output_ceiling_on(provider, model, api_key)
        .map(|_| anthropic_api::candidate_max_tokens_for(split_effort(model).1))
}

/// (The gateway calls this on app traffic; a judge path never does, so it keeps its own ceiling.)
/// Fill the request's ceiling for a candidate when the caller set none. An explicit value (an app's
/// own `max_tokens` through the gateway) is the caller's decision and is never overridden.
pub fn with_candidate_ceiling(provider: &str, model: &str, mut req: ChatRequest) -> ChatRequest {
    if req.max_tokens.is_none() {
        req.max_tokens = candidate_ceiling(provider, model);
    }
    req
}

/// Generate one **candidate** output: [`providers::generate`] / [`providers::generate_deterministic`]
/// with the candidate ceiling. `pin` requests deterministic sampling, as for the judge.
pub fn generate_candidate(
    cfg: &EngineConfig,
    provider: &str,
    model: &str,
    system_prompt: Option<&str>,
    input: &str,
    schema: Option<&Value>,
    pin: bool,
) -> Result<GenOutcome> {
    let req = with_candidate_ceiling(
        provider,
        model,
        ChatRequest::single(system_prompt, input, schema),
    );
    providers::generate_request(cfg, provider, model, &req, pin)
}

/// Generate one candidate from a target that carries **tools**: the catalog goes out as the
/// provider's `tools` (with `tool_choice: auto`, so "call nothing" stays a possible answer), and the
/// outcome's `output` is the rendered calls (`{"tool_calls":[…],"content"}`) rather than prose.
///
/// Refused by name, before any request, on a provider that cannot take caller tools: answering a
/// tool-use case through a path that drops the tool list would grade prose as if it were a choice.
pub fn generate_candidate_with_tools(
    cfg: &EngineConfig,
    provider: &str,
    model: &str,
    system_prompt: Option<&str>,
    input: &str,
    tools: &ToolCatalog,
    pin: bool,
) -> Result<GenOutcome> {
    refuse_tools_on(provider)?;
    let mut req = with_candidate_ceiling(
        provider,
        model,
        ChatRequest::single(system_prompt, input, None),
    );
    req.tools = Some(tools.openai_tools());
    req.tool_choice = Some(json!("auto"));
    let out = providers::generate_request_chat(cfg, provider, model, &req, pin)?;
    let mut gen = out.gen.clone();
    gen.output = crate::tool_render::render(&out);
    Ok(gen)
}

/// `Err` naming the provider when it cannot carry caller tools — the tool lane's up-front refusal.
pub fn refuse_tools_on(provider: &str) -> Result<()> {
    if supports_tools(provider) {
        return Ok(());
    }
    Err(EngineError::Other(format!(
        "target provider '{provider}' cannot take caller tools; a target with `tools_file` must use \
         an OpenAI-shaped provider (openai, openrouter). Claude models are reachable through \
         openrouter until Anthropic tool translation lands"
    )))
}

#[cfg(test)]
mod tests {
    use super::*;
    use lighttrack_core::Effort;

    #[test]
    fn a_candidate_gets_the_candidate_ceiling_and_a_judge_keeps_its_own() {
        assert_eq!(
            ceiling_on("anthropic", "opus", true),
            Some(anthropic_api::CANDIDATE_MAX_TOKENS)
        );
        assert!(
            anthropic_api::CANDIDATE_MAX_TOKENS > anthropic_api::max_tokens_for(None),
            "a candidate's ceiling must exceed a verdict's"
        );
        // The judge's selection is unchanged by this module.
        assert_eq!(
            providers::output_ceiling_on("anthropic", "opus", true),
            Some(4096)
        );
        assert_eq!(
            anthropic_api::candidate_max_tokens_for(Some(Effort::Max)),
            anthropic_api::max_tokens_for(Some(Effort::Max)),
            "the thinking tier is shared"
        );
    }

    #[test]
    fn only_the_bare_anthropic_api_gets_a_default_candidate_ceiling() {
        assert_eq!(
            ceiling_on("anthropic", "opus", false),
            None,
            "claude -p: no knob"
        );
        assert_eq!(ceiling_on("openai", "m", true), None);
        assert_eq!(ceiling_on("openrouter", "m", true), None);
        assert_eq!(ceiling_on("codex", "m", true), None);
    }

    #[test]
    fn an_explicit_ceiling_is_never_overridden() {
        let mut req = ChatRequest::single(None, "hi", None);
        req.max_tokens = Some(50);
        let out = with_candidate_ceiling("anthropic", "opus", req);
        assert_eq!(out.max_tokens, Some(50));
    }
}
