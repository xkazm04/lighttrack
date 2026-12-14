//! `templates/VERSIONS.toml`: the versions a rendered server pins, each with the URL it was read
//! from and the date. Embedded, so the binary and the templates it renders cannot disagree.

use serde::Deserialize;

/// The file as shipped.
pub const VERSIONS_TOML: &str = include_str!("../templates/VERSIONS.toml");

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Pin {
    pub name: String,
    pub ecosystem: String,
    pub version: String,
    pub role: String,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub read_on: String,
    #[serde(default)]
    pub note: Option<String>,
}

#[derive(Debug, Deserialize)]
struct File {
    pin: Vec<Pin>,
}

/// Every pin, in file order.
pub fn pins() -> Result<Vec<Pin>, String> {
    parse(VERSIONS_TOML)
}

pub fn parse(text: &str) -> Result<Vec<Pin>, String> {
    let f: File = toml::from_str(text).map_err(|e| format!("VERSIONS.toml: {e}"))?;
    Ok(f.pin)
}

/// The pinned version of `name` in `ecosystem`.
pub fn pinned(ecosystem: &str, name: &str) -> Option<String> {
    pins()
        .ok()?
        .into_iter()
        .find(|p| p.ecosystem == ecosystem && p.name == name)
        .map(|p| p.version)
}

/// The MCP protocol revision the templates are written to.
pub fn spec_revision() -> &'static str {
    "2026-07-28"
}

/// The oldest `read_on` date across all pins (`YYYY-MM-DD`): the template age `lt mcp new` prints.
pub fn oldest_read_on() -> Option<String> {
    pins().ok()?.into_iter().map(|p| p.read_on).min()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_spec_revision_constant_matches_the_file() {
        assert_eq!(
            pinned("spec", "modelcontextprotocol").as_deref(),
            Some(spec_revision())
        );
    }

    #[test]
    fn every_pin_carries_a_url_and_a_read_date() {
        for p in pins().expect("VERSIONS.toml parses") {
            assert!(p.url.starts_with("https://"), "{} has no url", p.name);
            assert_eq!(p.read_on.len(), 10, "{} read_on is YYYY-MM-DD", p.name);
            assert!(
                matches!(p.role.as_str(), "runtime" | "dev" | "tool" | "reference"),
                "{} has role {}",
                p.name,
                p.role
            );
        }
    }
}
