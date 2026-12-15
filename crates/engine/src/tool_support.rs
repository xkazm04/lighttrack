//! Which provider paths carry caller tools, asked at the three moments it matters.
//!
//! - Reading a spec: can this provider **ever** take tools ([`refuse_tools_on`])? No key is looked at,
//!   so checking a spec needs none.
//! - Starting a run: can it **here and now** ([`tools_ready`])?
//! - Sending a request: can it carry **this one** ([`check_tool_contract`])? The gateway asks it of
//!   every target in a chain before it spends a seat, and the dispatch asks it again.

use lighttrack_core::{family_of, ProviderFamily, ProviderId};

use crate::chat::ChatRequest;
use crate::{anthropic_api, EngineError, Refusal, Result};

/// Whether a provider id has a path that takes caller-defined tools: the OpenAI wire shape, passed
/// through as it is, and the Anthropic Messages API, translated. Everything else refuses before the
/// request.
pub fn supports_tools(provider: &str) -> bool {
    openai_shaped(provider) || translated(provider)
}

/// Matched the way the dispatch matches: on the id first (`openrouter`, `codex`), then the family.
fn openai_shaped(provider: &str) -> bool {
    let id = ProviderId::new(provider);
    id.as_str() == "openrouter"
        || family_of(provider) == ProviderFamily::OpenAi && id.as_str() != "codex"
}

fn translated(provider: &str) -> bool {
    !openai_shaped(provider) && family_of(provider) == ProviderFamily::Anthropic
}

/// `Err` naming the provider when no path of it can carry caller tools, whatever is configured.
pub fn refuse_tools_on(provider: &str) -> Result<()> {
    if supports_tools(provider) {
        return Ok(());
    }
    Err(EngineError::Other(format!(
        "provider '{provider}' cannot take caller tools; use anthropic (the Messages API, which \
         needs {}), openai or openrouter",
        anthropic_api::API_KEY_ENV
    )))
}

/// [`refuse_tools_on`], and what is configured here: without a key the `anthropic` provider is the
/// `claude -p` CLI, which takes one prompt and no tools.
pub fn tools_ready(provider: &str) -> Result<()> {
    ready(provider, anthropic_api::available())
}

fn ready(provider: &str, anthropic_key: bool) -> Result<()> {
    refuse_tools_on(provider)?;
    if translated(provider) && !anthropic_key {
        return Err(EngineError::Refused {
            kind: Refusal::MissingCredential,
            detail: format!(
                "provider '{provider}' takes caller tools through the Messages API only, which needs \
                 {}; without it the call would go to `claude -p`, which takes no tools. Set the key, \
                 or reach the model through openrouter",
                anthropic_api::API_KEY_ENV
            ),
        });
    }
    Ok(())
}

/// `Err` when `provider` cannot carry this request's tools, tool history included. A request with
/// neither is always fine.
pub fn check_tool_contract(provider: &str, req: &ChatRequest) -> Result<()> {
    contract(provider, req, anthropic_api::available())
}

fn contract(provider: &str, req: &ChatRequest, anthropic_key: bool) -> Result<()> {
    if !req.needs_tools() {
        return Ok(());
    }
    ready(provider, anthropic_key)?;
    if translated(provider) {
        anthropic_api::check_tools(req)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::ChatTurn;
    use serde_json::{json, Value};

    fn with_tools() -> ChatRequest {
        ChatRequest {
            turns: vec![ChatTurn::user("time?")],
            tools: Some(json!([{ "type": "function", "function": { "name": "now" } }])),
            ..Default::default()
        }
    }

    fn history(tools: Option<Value>) -> ChatRequest {
        let call = json!([{ "id": "c1", "type": "function",
            "function": { "name": "now", "arguments": "{}" } }]);
        let calling = ChatTurn {
            tool_calls: Some(call),
            ..ChatTurn::assistant("")
        };
        ChatRequest {
            turns: vec![ChatTurn::user("time?"), calling],
            tools,
            ..Default::default()
        }
    }

    #[test]
    fn the_openai_shape_and_the_messages_api_take_tools_and_the_rest_do_not() {
        for p in [
            "openai",
            "openrouter",
            "azure-openai",
            "anthropic",
            "claude",
        ] {
            assert!(supports_tools(p) && refuse_tools_on(p).is_ok(), "{p}");
        }
        for p in ["codex", "google", "mistral"] {
            let e = refuse_tools_on(p).unwrap_err().to_string();
            assert!(
                e.contains(&format!("'{p}'")) && e.contains("openrouter"),
                "{e}"
            );
        }
    }

    #[test]
    fn anthropic_is_ready_only_with_a_key_and_says_which() {
        assert!(ready("anthropic", true).is_ok());
        let e = ready("anthropic", false).unwrap_err();
        assert!(
            matches!(&e, EngineError::Refused { kind: Refusal::MissingCredential, detail }
                if detail.contains("ANTHROPIC_API_KEY") && detail.contains("claude -p")),
            "{e}"
        );
        // Nobody else's readiness turns on that key.
        assert!(ready("openai", false).is_ok() && ready("openrouter", false).is_ok());
        assert!(ready("google", true).is_err());
    }

    #[test]
    fn a_request_without_tools_is_never_held_to_the_contract() {
        let plain = ChatRequest::single(None, "hi", Some(&json!({ "type": "object" })));
        for p in ["anthropic", "codex", "google", "openai"] {
            assert!(contract(p, &plain, false).is_ok(), "{p}");
        }
    }

    #[test]
    fn a_request_the_messages_api_cannot_carry_is_refused_before_it_is_sent() {
        assert!(contract("anthropic", &with_tools(), true).is_ok());
        assert!(contract("anthropic", &with_tools(), false).is_err());
        assert!(contract("codex", &with_tools(), true).is_err());

        let both = ChatRequest {
            schema: Some(json!({ "type": "object" })),
            ..with_tools()
        };
        let e = contract("anthropic", &both, true).unwrap_err().to_string();
        assert!(e.contains("schema"), "{e}");
        assert!(contract("openai", &both, true).is_ok(), "OpenAI takes both");

        let e = contract("anthropic", &history(None), true).unwrap_err();
        assert!(e.to_string().contains("same `tools`"), "{e}");
        assert!(contract("anthropic", &history(with_tools().tools), true).is_ok());
        assert!(contract("openai", &history(None), true).is_ok());

        let custom = ChatRequest {
            tools: Some(json!([{ "type": "custom", "custom": { "name": "x" } }])),
            ..with_tools()
        };
        assert!(contract("anthropic", &custom, true).is_err());
    }
}
