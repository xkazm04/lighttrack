//! Project ids: the server's alphabet (README "Project ids are yours to choose"), checked here so a
//! bad `--project` is refused before any request, and a directory name is turned into one.

const MAX_ID_LEN: usize = 64;

/// Used when nothing of the directory name survives sanitizing (e.g. a name made of non-ASCII).
const FALLBACK_ID: &str = "my-app";

/// The same rule the API applies: 1-64 chars, first an ASCII letter or digit, then letters, digits,
/// `-`, `_` or `.`.
pub(crate) fn validate(id: &str) -> Result<(), String> {
    let len = id.chars().count();
    if len == 0 || len > MAX_ID_LEN {
        return Err(format!(
            "project id must be 1-{MAX_ID_LEN} characters (got {len})"
        ));
    }
    if !id.starts_with(|c: char| c.is_ascii_alphanumeric()) {
        return Err("project id must start with an ASCII letter or digit".to_string());
    }
    if let Some(bad) = id
        .chars()
        .find(|c| !(c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')))
    {
        return Err(format!(
            "project id may contain only ASCII letters, digits, '-', '_' and '.' (found '{bad}')"
        ));
    }
    Ok(())
}

/// A directory name made into a valid id: lowercased, every run of other characters collapsed to
/// one `-`, leading/trailing punctuation dropped, cut to 64. Lowercase because the id is typed into
/// env vars and URLs, where `My-App` and `my-app` being different projects only ever surprises.
pub(crate) fn sanitize(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for c in raw.chars().map(|c| c.to_ascii_lowercase()) {
        if c.is_ascii_alphanumeric() || matches!(c, '_' | '.') {
            out.push(c);
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    let start = out.trim_start_matches(|c: char| !c.is_ascii_alphanumeric());
    let mut id: String = start.chars().take(MAX_ID_LEN).collect();
    while id.ends_with(['-', '_', '.']) {
        id.pop();
    }
    if id.is_empty() {
        FALLBACK_ID.to_string()
    } else {
        id
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_directory_name_becomes_a_valid_readable_id() {
        assert_eq!(sanitize("My Project (v2)"), "my-project-v2");
        assert_eq!(sanitize("billing_api.v1"), "billing_api.v1");
        assert_eq!(sanitize("--.hidden--"), "hidden");
        assert_eq!(sanitize("a  --  b"), "a-b");
    }

    #[test]
    fn nothing_usable_falls_back_and_long_names_are_cut() {
        assert_eq!(sanitize("ěščř"), "my-app");
        assert_eq!(sanitize("..."), "my-app");
        let long = sanitize(&"x".repeat(100));
        assert_eq!(long.len(), 64);
        for raw in ["My Project (v2)", "ěščř", &"y-".repeat(50), "_x_"] {
            let id = sanitize(raw);
            assert!(validate(&id).is_ok(), "{raw:?} -> {id:?}");
        }
    }

    #[test]
    fn validation_matches_the_server_rule_and_names_what_broke() {
        assert!(validate("qa-demo").is_ok());
        assert!(validate("").unwrap_err().contains("1-64"));
        assert!(validate("-x").unwrap_err().contains("start"));
        assert!(validate("a b").unwrap_err().contains("' '"));
        assert!(validate(&"a".repeat(65)).is_err());
    }
}
