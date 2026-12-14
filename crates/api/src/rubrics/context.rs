//! The rubric's judge `context` at the API door: blank is absent, past the cap is refused.

use lighttrack_core::MAX_RUBRIC_CONTEXT_CHARS;

use crate::error::ApiError;

/// Normalize a submitted context. Empty or whitespace-only is the same statement as absence (a
/// templated rubric with an unfilled slot must not mint a context of nothing). Anything else is
/// kept verbatim, because indentation in an ownership map or a style guide carries meaning.
pub(crate) fn normalize(raw: Option<String>) -> Result<Option<String>, ApiError> {
    let Some(text) = raw.filter(|c| !c.trim().is_empty()) else {
        return Ok(None);
    };
    let n = text.chars().count();
    if n > MAX_RUBRIC_CONTEXT_CHARS {
        return Err(ApiError::bad_request(format!(
            "context is {n} characters; the cap is MAX_RUBRIC_CONTEXT_CHARS = \
             {MAX_RUBRIC_CONTEXT_CHARS} (every judge call pays for it as input tokens)"
        )));
    }
    Ok(Some(text))
}

/// The context a new version carries. The version route carries forward whatever the body omits,
/// so an omitted `context` inherits the parent's; a key that is present but blank is an explicit
/// "no context" for the new generation, the only way to drop one without a second endpoint.
pub(crate) fn for_version(
    submitted: Option<String>,
    parent: Option<&str>,
) -> Result<Option<String>, ApiError> {
    match submitted {
        None => Ok(parent.map(str::to_string)),
        Some(c) => normalize(Some(c)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok(r: Result<Option<String>, ApiError>) -> Option<String> {
        r.unwrap_or_else(|e| panic!("refused: {e}"))
    }

    #[test]
    fn blank_is_absent_and_text_is_kept_verbatim() {
        assert_eq!(ok(normalize(None)), None);
        assert_eq!(ok(normalize(Some(String::new()))), None);
        assert_eq!(ok(normalize(Some(" \n\t ".into()))), None);
        let map = "  sig-node: kubelet\n";
        assert_eq!(ok(normalize(Some(map.into()))).as_deref(), Some(map));
    }

    #[test]
    fn the_cap_counts_characters_and_the_refusal_names_it() {
        let at_cap = "é".repeat(MAX_RUBRIC_CONTEXT_CHARS);
        assert!(
            normalize(Some(at_cap.clone())).is_ok(),
            "the cap is in characters, not bytes"
        );
        let err = normalize(Some(format!("{at_cap}x")))
            .unwrap_err()
            .to_string();
        assert!(err.contains("MAX_RUBRIC_CONTEXT_CHARS"), "{err}");
        assert!(err.contains(&MAX_RUBRIC_CONTEXT_CHARS.to_string()), "{err}");
    }

    #[test]
    fn a_version_inherits_unless_the_body_speaks() {
        assert_eq!(ok(for_version(None, Some("map"))).as_deref(), Some("map"));
        assert_eq!(
            ok(for_version(Some("new".into()), Some("map"))).as_deref(),
            Some("new")
        );
        assert_eq!(ok(for_version(Some("  ".into()), Some("map"))), None);
    }
}
