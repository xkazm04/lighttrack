//! Whether a call is paid in money or out of a subscription seat's allowance, decided by the same
//! routing [`super::generate_once`] follows.
//!
//! A seat call can still carry a dollar figure (`claude -p` reports `total_cost_usd`; a Codex call
//! is priced from the book by tokens), but that figure is a list price, not spend. A caller that
//! enforces a money ceiling reads this bit so the list price is reported, not charged.

use lighttrack_core::{ProviderFamily, ProviderId};

use crate::{anthropic_api, EngineConfig};

/// True when a call to `provider` under `cfg` runs on a subscription seat rather than a metered key.
pub fn seat_metered(cfg: &EngineConfig, provider: &str) -> bool {
    seat_metered_on(provider, anthropic_api::available(), cfg.bare)
}

/// [`seat_metered`] with the key's presence and `--bare` given. The id-matched adapters first, as in
/// the dispatch: Codex strips the API keys from its child, so it is always a seat; OpenRouter always
/// bills its key. The Anthropic family takes the bare API when a key is set, and `claude -p` with
/// subscription OAuth otherwise, unless `--bare` (which bills the key, or refuses without one).
pub(crate) fn seat_metered_on(provider: &str, api_key: bool, bare: bool) -> bool {
    let id = ProviderId::new(provider);
    if id.as_str() == crate::codex::PROVIDER_ID {
        return true;
    }
    if id.as_str() == super::openrouter::PROVIDER_ID {
        return false;
    }
    lighttrack_core::family_of(provider) == ProviderFamily::Anthropic && !api_key && !bare
}

#[cfg(test)]
mod tests {
    use super::seat_metered_on;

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
}
