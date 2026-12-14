//! The TypeScript template: `@modelcontextprotocol/server` over stdio, zod v4 schemas, vitest
//! through an in-memory client, and the LightTrack connector in `src/telemetry.ts`.

mod project;
mod tool;

use crate::plan::Plan;
use crate::versions;

use super::{subst, RenderedFile};

macro_rules! template {
    ($path:literal) => {
        (
            $path,
            include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/templates/typescript/",
                $path
            )),
        )
    };
}

/// Every file under `templates/typescript/`.
pub(super) const TEMPLATES: &[(&str, &str)] = &[
    template!("README.md.tmpl"),
    template!("env.example.tmpl"),
    template!("evals/mcp/README.md"),
    template!("gitignore"),
    template!("package-lock.json.tmpl"),
    template!("package.json.tmpl"),
    template!("scripts/catalog.ts"),
    template!("src/index.ts"),
    template!("src/result.ts"),
    template!("src/telemetry.ts"),
    template!("src/upstream.ts"),
    template!("test/tools.test.ts"),
    template!("tsconfig.json"),
];

/// Where a template lands in the project, and whether it is `{{name}}`-substituted.
fn destination(template: &str) -> (String, bool) {
    match template {
        "gitignore" => (".gitignore".into(), false),
        "env.example.tmpl" => (".env.example".into(), true),
        t => match t.strip_suffix(".tmpl") {
            Some(stem) => (stem.to_string(), true),
            None => (t.to_string(), false),
        },
    }
}

/// The Inspector's `engines.node`, as read with its pin (2.19.0).
const INSPECTOR_NODE: &str = "^22.23.4, ^24.22.1 or >=26.12.1";

pub(super) fn render(plan: &Plan) -> Result<Vec<RenderedFile>, String> {
    if plan.tools.is_empty() {
        return Err("the plan has no tools to render".into());
    }
    if !npm_name(&plan.server.name) {
        return Err(format!(
            "server name `{}` is not a valid npm package name (lowercase letters, digits, `-`, `.`, `_`)",
            plan.server.name
        ));
    }
    let env = project::Env::of(plan)?;
    let tools: Vec<tool::Rendered> = plan
        .tools
        .iter()
        .map(|t| tool::render(t, &env))
        .collect::<Result<_, _>>()?;
    let mut seen = std::collections::BTreeSet::new();
    for t in &tools {
        if !seen.insert(t.module.clone()) {
            return Err(format!("two tools render to src/tools/{}.ts", t.module));
        }
    }

    let vars = vars(plan, &env, &tools);
    let mut files = Vec::new();
    for (template, body) in TEMPLATES {
        let (path, substituted) = destination(template);
        let contents = if substituted {
            subst(body, &vars, "npm").map_err(|e| format!("{template}: {e}"))?
        } else {
            (*body).to_string()
        };
        files.push(RenderedFile { path, contents });
    }
    files.push(project::config(plan, &env));
    files.push(project::server(&tools));
    files.push(project::samples(plan, &env, &tools));
    files.extend(tools.into_iter().map(|t| t.file));
    files.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(files)
}

fn vars(plan: &Plan, env: &project::Env, tools: &[tool::Rendered]) -> Vec<(&'static str, String)> {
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
        ("description_json", super::js_str(&description)),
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
            tools.first().map(|t| t.name.clone()).unwrap_or_default(),
        ),
        ("inspector_node", INSPECTOR_NODE.to_string()),
        ("read_on", versions::oldest_read_on().unwrap_or_default()),
        ("base_url_env", env.base_url_env.clone()),
        ("base_url", env.base_url.clone()),
        ("credential_lines", credential_lines),
    ]
}

/// Unscoped npm package names: lowercase, URL-safe, not starting with `.` or `_`, at most 214.
fn npm_name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 214
        && !s.starts_with(['.', '_'])
        && s.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '-' | '.' | '_'))
}

fn first_sentence(s: &str) -> String {
    let s = s.trim();
    match s.find(". ") {
        Some(i) => s[..=i].to_string(),
        None => s.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn destinations_drop_tmpl_and_restore_dotfiles() {
        assert_eq!(
            destination("package.json.tmpl"),
            ("package.json".into(), true)
        );
        assert_eq!(
            destination("env.example.tmpl"),
            (".env.example".into(), true)
        );
        assert_eq!(destination("gitignore"), (".gitignore".into(), false));
        assert_eq!(destination("src/index.ts"), ("src/index.ts".into(), false));
    }

    #[test]
    fn npm_names() {
        assert!(npm_name("petstore-mcp"));
        assert!(!npm_name("Petstore"));
        assert!(!npm_name("_private"));
        assert!(!npm_name("a b"));
    }
}
