//! The Python template: the `mcp` SDK's `MCPServer` over stdio, the plan's schemas published as
//! written and enforced by middleware, pytest through an in-process client, and the LightTrack
//! connector in `telemetry.py` exporting through a vendored copy of the client's `otel_json.py`.

mod literal;
mod project;
mod tool;

use crate::plan::Plan;
use crate::versions;

use super::env::Env;
use super::{subst, vars, RenderedFile};

macro_rules! template {
    ($path:literal) => {
        (
            $path,
            include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/templates/python/",
                $path
            )),
        )
    };
}

/// Every file under `templates/python/`. `src/pkg/` lands at `src/<module>/`.
pub(super) const TEMPLATES: &[(&str, &str)] = &[
    template!("README.md.tmpl"),
    template!("env.example.tmpl"),
    template!("evals/mcp/README.md"),
    template!("gitignore"),
    template!("pyproject.toml.tmpl"),
    template!("scripts/catalog.py.tmpl"),
    template!("src/pkg/__init__.py"),
    template!("src/pkg/__main__.py"),
    template!("src/pkg/eval/__init__.py"),
    template!("src/pkg/eval/__main__.py"),
    template!("src/pkg/eval/endpoint.py"),
    template!("src/pkg/eval/harness.py"),
    template!("src/pkg/eval/model.py"),
    template!("src/pkg/eval/policy.py"),
    template!("src/pkg/http/__init__.py"),
    template!("src/pkg/http/__main__.py"),
    template!("src/pkg/http/app.py"),
    template!("src/pkg/http/auth.py"),
    template!("src/pkg/http/config.py"),
    template!("src/pkg/result.py"),
    template!("src/pkg/telemetry.py"),
    template!("src/pkg/tooling.py"),
    template!("src/pkg/tools/__init__.py"),
    template!("src/pkg/upstream.py"),
    template!("src/pkg/validation.py"),
    template!("tests/test_eval.py.tmpl"),
    template!("tests/test_http.py.tmpl"),
    template!("tests/test_tools.py.tmpl"),
];

/// LightTrack's OTLP/JSON exporter, vendored into every project: the client is not on PyPI, and
/// one source means a fix to the exporter reaches the next render.
const OTEL_JSON: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../clients/python/lighttrack/otel_json.py"
));

/// Import names a server package may not take: the dependencies it imports, and the names the
/// rendered tests and scripts import by bare name.
const RESERVED_MODULES: &[&str] = &[
    "anyio",
    "jsonschema",
    "mcp",
    "mcp_types",
    "opentelemetry",
    "pydantic",
    "pytest",
    "samples",
    "scripts",
    "tests",
];

/// Where a template lands, and whether it is `{{name}}`-substituted.
fn destination(template: &str, module: &str) -> (String, bool) {
    let (path, substituted) = match template {
        "gitignore" => (".gitignore".to_string(), false),
        "env.example.tmpl" => (".env.example".to_string(), true),
        t => match t.strip_suffix(".tmpl") {
            Some(stem) => (stem.to_string(), true),
            None => (t.to_string(), false),
        },
    };
    match path.strip_prefix("src/pkg/") {
        Some(rest) => (format!("src/{module}/{rest}"), substituted),
        None => (path, substituted),
    }
}

pub(super) fn render(plan: &Plan) -> Result<Vec<RenderedFile>, String> {
    if plan.tools.is_empty() {
        return Err("the plan has no tools to render".into());
    }
    let module = module_name(&plan.server.name)?;
    let env = Env::of(plan)?;
    let tools: Vec<tool::Rendered> = plan
        .tools
        .iter()
        .map(|t| tool::render(t, &env, &module))
        .collect::<Result<_, _>>()?;
    let mut seen = std::collections::BTreeSet::new();
    for t in &tools {
        if !seen.insert(t.module.clone()) {
            return Err(format!(
                "two tools render to src/{module}/tools/{}.py",
                t.module
            ));
        }
    }

    let mut vars = vars::common(plan, &env);
    vars.push(("module", module.clone()));
    vars.push((
        "inspector",
        versions::pinned("npm", "@modelcontextprotocol/inspector").unwrap_or_default(),
    ));
    let mut files = Vec::new();
    for (template, body) in TEMPLATES {
        let (path, substituted) = destination(template, &module);
        let contents = if substituted {
            subst(body, &vars, "pypi").map_err(|e| format!("{template}: {e}"))?
        } else {
            (*body).to_string()
        };
        files.push(RenderedFile { path, contents });
    }
    files.push(RenderedFile {
        path: format!("src/{module}/otel_json.py"),
        contents: format!(
            "# Vendored by `lt mcp new` from LightTrack's clients/python/lighttrack/otel_json.py.\n{OTEL_JSON}"
        ),
    });
    files.push(project::config(plan, &env, &module));
    files.push(project::server(&tools, &module));
    files.push(project::samples(plan, &env));
    files.extend(tools.into_iter().map(|t| t.file));
    files.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(files)
}

/// The import name for a distribution name: `petstore-mcp` → `petstore_mcp`. The distribution name
/// must be a valid PEP 508 name; the import name must not shadow a dependency.
fn module_name(dist: &str) -> Result<String, String> {
    let valid = !dist.is_empty()
        && dist.starts_with(|c: char| c.is_ascii_alphabetic())
        && dist.ends_with(|c: char| c.is_ascii_alphanumeric())
        && dist
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
    if !valid {
        return Err(format!(
            "server name `{dist}` is not a valid Python package name (letters, digits, `-`, `_`, `.`; \
             starting with a letter)"
        ));
    }
    let module: String = dist
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect();
    if RESERVED_MODULES.contains(&module.as_str()) || literal::is_keyword(&module) {
        return Err(format!(
            "server name `{dist}` would import as `{module}`, which shadows a name the server needs; \
             rename the server in the plan"
        ));
    }
    Ok(module)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn destinations_place_the_package_and_restore_dotfiles() {
        assert_eq!(
            destination("src/pkg/result.py", "petstore_mcp"),
            ("src/petstore_mcp/result.py".into(), false)
        );
        assert_eq!(
            destination("pyproject.toml.tmpl", "m"),
            ("pyproject.toml".into(), true)
        );
        assert_eq!(
            destination("env.example.tmpl", "m"),
            (".env.example".into(), true)
        );
        assert_eq!(destination("gitignore", "m"), (".gitignore".into(), false));
    }

    #[test]
    fn module_names() {
        assert_eq!(module_name("petstore-mcp").unwrap(), "petstore_mcp");
        assert_eq!(module_name("Pet.Store").unwrap(), "pet_store");
        assert!(module_name("mcp").unwrap_err().contains("shadows"));
        assert!(module_name("class").is_err());
        assert!(module_name("3d-mcp").is_err());
        assert!(module_name("a b").is_err());
    }
}
