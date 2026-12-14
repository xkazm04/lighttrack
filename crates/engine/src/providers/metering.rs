//! Whether a generation is metered by a subscription seat or billed per token.
//!
//! Two CLIs answer on a seat: the Codex CLI always, and `claude -p` when no `ANTHROPIC_API_KEY`
//! sends the call to the Messages API instead. A seat call costs allowance, not dollars, yet the
//! Claude CLI still reports a list-price figure for it. A cost guard that adds that figure to real
//! spend halts a run that billed nothing; one that knows the difference can bind the money and
//! report the rest.
//!
//! This mirrors the routing in [`super::generate_once`], and must: a provider classified here as a
//! seat is one whose calls that dispatch sends to a CLI.

use lighttrack_core::{family_of, ProviderFamily, ProviderId};

/// How a call is paid for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Metering {
    /// A subscription seat: the call spends allowance, and any dollar figure for it is notional.
    Seat,
    /// Billed per token (or by the operator's own endpoint).
    Paid,
}

/// The one fact of this process's environment that metering turns on, read once and passed
/// around: whether an `ANTHROPIC_API_KEY` sends Anthropic calls to the Messages API.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Routing {
    pub anthropic_api_key: bool,
}

impl Routing {
    /// The routing this process would use right now.
    pub fn current() -> Routing {
        Routing {
            anthropic_api_key: crate::anthropic_api::available(),
        }
    }

    /// How a generation by `provider` is metered under this routing.
    pub fn metering_of(&self, provider: &str) -> Metering {
        let id = ProviderId::new(provider);
        if id.as_str() == super::openrouter::PROVIDER_ID {
            return Metering::Paid;
        }
        if id.as_str() == crate::codex::PROVIDER_ID {
            return Metering::Seat;
        }
        match family_of(provider) {
            ProviderFamily::Anthropic if !self.anthropic_api_key => Metering::Seat,
            _ => Metering::Paid,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn metering_with(provider: &str, anthropic_api_key: bool) -> Metering {
        Routing { anthropic_api_key }.metering_of(provider)
    }

    #[test]
    fn the_two_clis_are_seats_and_every_api_is_paid() {
        for key in [false, true] {
            assert_eq!(metering_with("codex", key), Metering::Seat);
            for paid in [
                "openai",
                "google",
                "gemini",
                "openrouter",
                "mistral",
                "http",
            ] {
                assert_eq!(metering_with(paid, key), Metering::Paid, "{paid}");
            }
        }
    }

    /// The same provider name is a seat or a bill depending on whether a key routes it to the
    /// Messages API, which is exactly the fork in `providers::generate_once`.
    #[test]
    fn claude_is_a_seat_only_while_no_api_key_routes_it_to_the_messages_api() {
        for name in ["claude", "anthropic", "claude-code"] {
            assert_eq!(metering_with(name, false), Metering::Seat, "{name}");
            assert_eq!(metering_with(name, true), Metering::Paid, "{name}");
        }
    }

    /// OpenRouter is matched on its id before any family routing, so an Anthropic model behind it
    /// is still a paid call.
    #[test]
    fn a_gateway_serving_claude_models_is_paid() {
        assert_eq!(metering_with("openrouter", false), Metering::Paid);
    }
}
