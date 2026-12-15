//! Whether a generation is metered by a subscription seat or billed per token.
//!
//! Two CLIs answer on a seat: the Codex CLI always, and `claude -p` on subscription OAuth, which is
//! the route when no `ANTHROPIC_API_KEY` sends the call to the Messages API and `--bare` is off. A
//! seat call costs allowance, not dollars, yet the Claude CLI still reports a list-price figure for
//! it (and a Codex call is priced from the book by tokens). A cost guard that adds that figure to
//! real spend halts a run that billed nothing; one that knows the difference can bind the money and
//! report the rest.
//!
//! This mirrors the routing in [`super::generate_once`], and must: a provider classified here as a
//! seat is one whose calls that dispatch sends to a CLI on a subscription login.

use lighttrack_core::{family_of, ProviderFamily, ProviderId};

use crate::EngineConfig;

/// How a call is paid for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Metering {
    /// A subscription seat: the call spends allowance, and any dollar figure for it is notional.
    Seat,
    /// Billed per token (or by the operator's own endpoint).
    Paid,
}

/// The facts metering turns on, read once and passed around: whether an `ANTHROPIC_API_KEY` sends
/// Anthropic calls to the Messages API, and whether `--bare` makes `claude -p` bill that key (or
/// refuse without one) instead of the subscription login.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Routing {
    pub anthropic_api_key: bool,
    pub bare: bool,
}

impl Routing {
    /// The routing this process would use right now, with `--bare` off.
    pub fn current() -> Routing {
        Routing {
            anthropic_api_key: crate::anthropic_api::available(),
            bare: false,
        }
    }

    /// The routing an engine configured as `cfg` dispatches by.
    pub fn of(cfg: &EngineConfig) -> Routing {
        Routing {
            bare: cfg.bare,
            ..Routing::current()
        }
    }

    /// How a generation by `provider` is metered under this routing. The id-matched adapters
    /// first, as in the dispatch: Codex strips the API keys from its child, so it is always a seat;
    /// OpenRouter always bills its key. The Anthropic family is a seat only on the OAuth path.
    pub fn metering_of(&self, provider: &str) -> Metering {
        let id = ProviderId::new(provider);
        if id.as_str() == super::openrouter::PROVIDER_ID {
            return Metering::Paid;
        }
        if id.as_str() == crate::codex::PROVIDER_ID {
            return Metering::Seat;
        }
        match family_of(provider) {
            ProviderFamily::Anthropic if !self.anthropic_api_key && !self.bare => Metering::Seat,
            _ => Metering::Paid,
        }
    }
}

/// True when a call to `provider` under `cfg` runs on a subscription seat rather than a metered key:
/// [`Routing::of`] and [`Routing::metering_of`] as one question.
pub fn seat_metered(cfg: &EngineConfig, provider: &str) -> bool {
    Routing::of(cfg).metering_of(provider) == Metering::Seat
}

#[cfg(test)]
mod tests {
    use super::*;

    fn metering_with(provider: &str, anthropic_api_key: bool) -> Metering {
        Routing {
            anthropic_api_key,
            bare: false,
        }
        .metering_of(provider)
    }

    fn seat_metered_on(provider: &str, anthropic_api_key: bool, bare: bool) -> bool {
        Routing {
            anthropic_api_key,
            bare,
        }
        .metering_of(provider)
            == Metering::Seat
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

    #[test]
    fn seats_are_the_cli_paths_without_a_billing_key() {
        // Codex is a seat whatever the environment holds: the adapter strips the keys.
        assert!(seat_metered_on("codex", true, false));
        assert!(seat_metered_on("codex", false, true));
        // `claude -p` on OAuth, and only when nothing routes the call to a key.
        assert!(seat_metered_on("anthropic", false, false));
        assert!(!seat_metered_on("anthropic", true, false), "the bare API");
        assert!(
            !seat_metered_on("anthropic", false, true),
            "--bare bills the key"
        );
        // Metered APIs, including the gateway that serves Anthropic models.
        for p in ["openai", "google", "openrouter", "mistral"] {
            assert!(!seat_metered_on(p, false, false), "{p}");
        }
    }

    /// The engine's own flag reaches the classifier: an engine on `--bare` never meters a seat.
    #[test]
    fn seat_metered_reads_bare_from_the_engine_config() {
        let cfg = EngineConfig {
            bare: true,
            ..EngineConfig::default()
        };
        assert!(!seat_metered(&cfg, "anthropic"));
        assert!(seat_metered(&cfg, "codex"));
    }
}
