//! `{{name}}` substitution for the few templated files. `{{pin:<package>}}` resolves against
//! `VERSIONS.toml`. A placeholder with no value is an error, never an empty string: a rendered
//! `package.json` with a blank version would install whatever is latest.

use crate::versions;

/// Replace every `{{key}}` in `template` from `vars`, and every `{{pin:<name>}}` from the pinned
/// versions of `ecosystem`. Unknown keys and unterminated braces are errors.
pub fn subst(template: &str, vars: &[(&str, String)], ecosystem: &str) -> Result<String, String> {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(start) = rest.find("{{") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        let end = after
            .find("}}")
            .ok_or_else(|| format!("unterminated `{{{{` in template near `{}`", head(after)))?;
        let key = after[..end].trim();
        let value = match key.strip_prefix("pin:") {
            Some(name) => versions::pinned(ecosystem, name)
                .ok_or_else(|| format!("no {ecosystem} pin for `{name}` in VERSIONS.toml"))?,
            None => vars
                .iter()
                .find(|(k, _)| *k == key)
                .map(|(_, v)| v.clone())
                .ok_or_else(|| format!("template placeholder `{key}` has no value"))?,
        };
        out.push_str(&value);
        rest = &after[end + 2..];
    }
    out.push_str(rest);
    Ok(out)
}

fn head(s: &str) -> &str {
    let n = s.char_indices().nth(24).map_or(s.len(), |(i, _)| i);
    &s[..n]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vars_and_pins_resolve_and_gaps_are_errors() {
        let got = subst(
            "{{name}}@{{ pin:zod }}",
            &[("name", "petstore-mcp".into())],
            "npm",
        )
        .unwrap();
        assert_eq!(
            got,
            format!("petstore-mcp@{}", versions::pinned("npm", "zod").unwrap())
        );
        assert!(subst("{{missing}}", &[], "npm")
            .unwrap_err()
            .contains("missing"));
        assert!(subst("{{pin:left-pad}}", &[], "npm")
            .unwrap_err()
            .contains("left-pad"));
        assert!(subst("a {{name", &[("name", "x".into())], "npm").is_err());
        assert_eq!(
            subst("no braces ${x} {a}", &[], "npm").unwrap(),
            "no braces ${x} {a}"
        );
    }
}
