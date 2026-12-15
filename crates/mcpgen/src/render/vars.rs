//! The `{{name}}` values every language's README, environment file and manifest share.

use crate::plan::Plan;
use crate::versions;

use super::env::Env;
use super::js_str;

/// The Inspector's `engines.node`, as read with its pin (2.19.0).
pub(crate) const INSPECTOR_NODE: &str = "^22.23.4, ^24.22.1 or >=26.12.1";

pub(crate) fn common(plan: &Plan, env: &Env) -> Vec<(&'static str, String)> {
    let s = &plan.server;
    let label = s.title.clone().unwrap_or_else(|| s.name.clone());
    let description = format!("MCP server for {label}, rendered by lt mcp new.");
    let tools_list: Vec<String> = plan
        .tools
        .iter()
        .map(|t| {
            format!(
                "- `{}`: {} `{} {}`",
                t.name,
                first_sentence(&t.description),
                t.method,
                t.path
            )
        })
        .collect();
    let missing = super::not_rendered(plan);
    let not_rendered = if missing.is_empty() {
        String::new()
    } else {
        format!(
            "\nNot rendered yet (this template writes tools only): {}. They stay in `mcp/plan.json`.\n",
            missing.join(", ")
        )
    };
    let mut rows = vec![format!(
        "| `{}` | Upstream base URL (default `{}`) |",
        env.base_url_env,
        if env.base_url.is_empty() {
            "none: required"
        } else {
            &env.base_url
        }
    )];
    for a in &env.auth {
        rows.push(format!(
            "| `{}` | Credential for the `{}` scheme ({}) |",
            a.env, a.id, a.kind
        ));
    }
    let credential_lines: String = env
        .auth
        .iter()
        .map(|a| format!("# Credential for the `{}` scheme.\n{}=\n", a.id, a.env))
        .collect();
    vec![
        ("name", s.name.clone()),
        ("version", s.version.clone()),
        // JSON string syntax, which is also a valid TOML basic string.
        ("description_json", js_str(&description)),
        (
            "title_line",
            s.title
                .as_ref()
                .map_or_else(String::new, |t| format!("**{t}.** ")),
        ),
        ("spec", versions::spec_revision().to_string()),
        ("env_rows", rows.join("\n")),
        ("tools_list", tools_list.join("\n")),
        ("not_rendered", not_rendered),
        (
            "first_tool",
            plan.tools
                .first()
                .map(|t| t.name.clone())
                .unwrap_or_default(),
        ),
        ("inspector_node", INSPECTOR_NODE.to_string()),
        ("read_on", versions::oldest_read_on().unwrap_or_default()),
        ("base_url_env", env.base_url_env.clone()),
        ("base_url", env.base_url.clone()),
        ("credential_lines", credential_lines),
        ("oauth_scopes", oauth_scopes(plan)),
    ]
}

/// The plan's default required scopes for the HTTP entry, as the README and `.env.example` name them.
fn oauth_scopes(plan: &Plan) -> String {
    match plan.server.oauth.as_ref().map(|o| o.scopes.as_slice()) {
        Some(scopes) if !scopes.is_empty() => format!("`{}`", scopes.join(" ")),
        _ => "none".into(),
    }
}

fn first_sentence(s: &str) -> String {
    let s = s.trim();
    match s.find(". ") {
        Some(i) => s[..=i].to_string(),
        None => s.to_string(),
    }
}
