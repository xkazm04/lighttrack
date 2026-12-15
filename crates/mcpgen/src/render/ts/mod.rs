//! The TypeScript template: `@modelcontextprotocol/server` over stdio and Streamable HTTP (an OAuth
//! resource server, `src/http/`), zod v4 schemas, vitest through an in-memory client, and the
//! LightTrack connector in `src/telemetry.ts`.

mod project;
mod tool;

use crate::plan::Plan;

use super::env::Env;
use super::{subst, vars, RenderedFile};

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
    template!("src/eval/harness.ts"),
    template!("src/eval/http.ts"),
    template!("src/eval/model.ts"),
    template!("src/eval/policy.ts"),
    template!("src/eval/serve.ts"),
    template!("src/http/app.ts"),
    template!("src/http/auth.ts"),
    template!("src/http/config.ts"),
    template!("src/http/serve.ts"),
    template!("src/index.ts"),
    template!("src/result.ts"),
    template!("src/telemetry.ts"),
    template!("src/upstream.ts"),
    template!("test/eval.test.ts"),
    template!("test/http.test.ts"),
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
    let env = Env::of(plan)?;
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

    let vars = vars::common(plan, &env);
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

/// Unscoped npm package names: lowercase, URL-safe, not starting with `.` or `_`, at most 214.
fn npm_name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 214
        && !s.starts_with(['.', '_'])
        && s.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '-' | '.' | '_'))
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
