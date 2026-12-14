//! `lt mcp new`: a plan rendered into a server project.
//!
//! Three kinds of file come out. Static files are copied verbatim from `templates/<lang>/`
//! (embedded, so the binary and its templates cannot drift); a few are `{{name}}`-substituted
//! (`subst`); the plan-specific ones (identity, server wiring, one file per tool, test samples) are
//! emitted here. Every dependency version comes from `VERSIONS.toml`. No template engine.

mod call;
mod env;
mod py;
mod sample;
mod subst;
mod ts;
mod vars;
mod zod;

use crate::plan::Plan;

pub use subst::subst;

/// The template language.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    TypeScript,
    Python,
}

impl Lang {
    pub fn parse(s: &str) -> Result<Lang, String> {
        match s.trim().to_ascii_lowercase().as_str() {
            "ts" | "typescript" => Ok(Lang::TypeScript),
            "py" | "python" => Ok(Lang::Python),
            other => Err(format!("unknown --lang `{other}`; expected `ts` or `py`")),
        }
    }
}

/// One file of a rendered project, at a `/`-separated path relative to the project root.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderedFile {
    pub path: String,
    pub contents: String,
}

/// Render `plan` as a project in `lang`. Fails on a plan the templates cannot express (a binding to
/// an argument the schema lacks, an unknown security scheme, two tools with one file name, and for
/// Python an argument name that cannot be a keyword parameter).
pub fn render(plan: &Plan, lang: Lang) -> Result<Vec<RenderedFile>, String> {
    match lang {
        Lang::TypeScript => ts::render(plan),
        Lang::Python => py::render(plan),
    }
}

/// Every file under `templates/<lang>/`, as (template path, contents). The template-files test
/// holds this list to the directory, so a template added on disk but not embedded fails the build.
pub fn template_files(lang: Lang) -> &'static [(&'static str, &'static str)] {
    match lang {
        Lang::TypeScript => ts::TEMPLATES,
        Lang::Python => py::TEMPLATES,
    }
}

/// Plan parts no template renders yet, for the CLI to say so rather than drop them silently.
pub fn not_rendered(plan: &Plan) -> Vec<String> {
    let mut out = Vec::new();
    if !plan.resources.is_empty() {
        out.push(format!("{} resource template(s)", plan.resources.len()));
    }
    if !plan.prompts.is_empty() {
        out.push(format!("{} prompt(s)", plan.prompts.len()));
    }
    out
}

/// A JavaScript / TypeScript string literal (JSON's string syntax is a subset).
pub(crate) fn js_str(s: &str) -> String {
    serde_json::Value::String(s.to_string()).to_string()
}

/// `s` as a property name: bare when it is an identifier, quoted otherwise.
pub(crate) fn js_key(s: &str) -> String {
    let mut chars = s.chars();
    let ident = chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_' || c == '$')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$');
    if ident {
        s.to_string()
    } else {
        js_str(s)
    }
}

/// `obj.key` or `obj["key"]`.
pub(crate) fn js_member(obj: &str, key: &str) -> String {
    let k = js_key(key);
    if k.starts_with('"') {
        format!("{obj}[{k}]")
    } else {
        format!("{obj}.{k}")
    }
}

/// An environment-variable-safe upper-case stem: `pet-store` → `PET_STORE`.
pub(crate) fn env_stem(s: &str) -> String {
    let mut out: String = s
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_uppercase()
            } else {
                '_'
            }
        })
        .collect();
    if out.starts_with(|c: char| c.is_ascii_digit()) {
        out.insert(0, '_');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_members_and_env_stems() {
        assert_eq!(js_key("pet_id"), "pet_id");
        assert_eq!(js_key("pet-id"), "\"pet-id\"");
        assert_eq!(js_member("args", "pet_id"), "args.pet_id");
        assert_eq!(js_member("args", "pet-id"), "args[\"pet-id\"]");
        assert_eq!(env_stem("pet-store"), "PET_STORE");
        assert_eq!(env_stem("3d"), "_3D");
        assert_eq!(js_str("a \"b\"\n"), "\"a \\\"b\\\"\\n\"");
    }

    #[test]
    fn languages_parse_by_short_and_long_name() {
        assert_eq!(Lang::parse("TS"), Ok(Lang::TypeScript));
        assert_eq!(Lang::parse("py"), Ok(Lang::Python));
        assert_eq!(Lang::parse("Python"), Ok(Lang::Python));
        assert!(Lang::parse("go").unwrap_err().contains("`py`"));
    }
}
