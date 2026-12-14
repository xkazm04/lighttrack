//! The one spelling of a judge: `provider/model`.
//!
//! A benchmark names its judge as `[provider/]model`, and a bare name means Anthropic
//! (`claude -p`). Every verdict and every calibration is written under the two-part form
//! (`scored_by`, `CalibrationRecord.judge`), so anything that looks a judge up by the benchmark's
//! own spelling must go through here first: a benchmark that says `claude-haiku-4-5` and a
//! calibration recorded under `anthropic/claude-haiku-4-5` are the same judge, and comparing the
//! two strings says they are not.
//!
//! This is deliberately not [`crate::model_id::canonicalize`]: that folds case, date suffixes and
//! pricing lanes for the price book, and stored `scored_by` strings were never written through it.
//! The rule here is the one the engine dispatches by, nothing more.

/// The provider a judge spec with no `provider/` prefix runs on.
pub const DEFAULT_JUDGE_PROVIDER: &str = "anthropic";

/// Split a `[provider/]model` judge spec into `(provider, model)`. No prefix, or an empty half,
/// means the whole spec is an Anthropic model name.
pub fn split_judge_spec(spec: &str) -> (String, String) {
    match spec.split_once('/') {
        Some((p, m)) if !p.is_empty() && !m.is_empty() => (p.to_string(), m.to_string()),
        _ => (DEFAULT_JUDGE_PROVIDER.to_string(), spec.to_string()),
    }
}

/// The canonical key of a judge spec: always `provider/model`. Idempotent.
pub fn canonical_judge_key(spec: &str) -> String {
    let (provider, model) = split_judge_spec(spec.trim());
    format!("{provider}/{model}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bare_name_is_an_anthropic_model_and_a_prefixed_one_is_kept() {
        assert_eq!(
            canonical_judge_key("claude-haiku-4-5"),
            "anthropic/claude-haiku-4-5"
        );
        assert_eq!(
            canonical_judge_key("google/gemini-2.5-flash"),
            "google/gemini-2.5-flash"
        );
        // An effort suffix is part of the model half and survives.
        assert_eq!(canonical_judge_key("opus@xhigh"), "anthropic/opus@xhigh");
        // Only the first slash separates the provider.
        assert_eq!(
            canonical_judge_key("openrouter/meta/llama-4"),
            "openrouter/meta/llama-4"
        );
    }

    #[test]
    fn canonicalising_twice_changes_nothing() {
        for spec in [
            "haiku",
            "anthropic/haiku",
            "codex/gpt-5.6-sol@low",
            " haiku ",
        ] {
            let once = canonical_judge_key(spec);
            assert_eq!(canonical_judge_key(&once), once);
        }
        // A degenerate slash is a name, not an empty provider.
        assert_eq!(canonical_judge_key("/haiku"), "anthropic//haiku");
        assert_eq!(
            split_judge_spec("haiku/"),
            ("anthropic".into(), "haiku/".into())
        );
    }
}
