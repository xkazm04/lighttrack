//! The petstore plan rendered in each language, held to committed goldens. Only the files the
//! renderer WRITES are goldened (identity, wiring, one per tool, samples, the substituted manifests);
//! verbatim template copies are the templates themselves, and the Python project's vendored
//! `otel_json.py` is the client's file. `UPDATE_GOLDEN=1` rewrites the goldens.

use std::path::PathBuf;

use lighttrack_mcpgen::render::{render, template_files, Lang};
use lighttrack_mcpgen::Plan;

const PLAN: &str = include_str!("../../../fixtures/mcp/petstore.plan.json");

/// A dotfile would be caught by the repository's `.env.*` ignore rule; goldens store it as `dot-…`.
fn golden_name(path: &str) -> String {
    path.split('/')
        .map(|seg| match seg.strip_prefix('.') {
            Some(rest) => format!("dot-{rest}"),
            None => seg.to_string(),
        })
        .collect::<Vec<_>>()
        .join("/")
}

/// Check (or with `UPDATE_GOLDEN=1` write) every written file of `lang`; returns how many.
fn check_goldens(lang: Lang, dir: &str) -> usize {
    let plan: Plan = serde_json::from_str(PLAN).expect("plan parses");
    let files = render(&plan, lang).expect("renders");
    let verbatim: Vec<&str> = template_files(lang)
        .iter()
        .filter(|(p, _)| !p.ends_with(".tmpl"))
        .map(|(_, body)| *body)
        .collect();
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/golden")
        .join(dir);
    let update = std::env::var("UPDATE_GOLDEN").is_ok_and(|v| v == "1");
    let mut checked = 0;
    for f in &files {
        // The lockfile is npm's output (held by versions_pinned.rs).
        if verbatim.contains(&f.contents.as_str())
            || f.path == "package-lock.json"
            || f.path.ends_with("/otel_json.py")
        {
            continue;
        }
        let path = root.join(golden_name(&f.path));
        if update {
            std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
            std::fs::write(&path, &f.contents).expect("write golden");
        }
        let want = std::fs::read_to_string(&path)
            .unwrap_or_else(|_| panic!("no golden for {} (UPDATE_GOLDEN=1 writes it)", f.path));
        assert_eq!(
            f.contents.replace("\r\n", "\n"),
            want.replace("\r\n", "\n"),
            "{} drifted from its golden; if intended, rerun with UPDATE_GOLDEN=1",
            f.path
        );
        checked += 1;
    }
    checked
}

#[test]
fn the_petstore_plan_renders_as_its_typescript_goldens() {
    // 8 tools + config, server, samples + package.json, README.md, .env.example.
    assert_eq!(check_goldens(Lang::TypeScript, "ts-petstore"), 14);
}

#[test]
fn the_petstore_plan_renders_as_its_python_goldens() {
    // 8 tools + config, server, samples + pyproject.toml, README.md, .env.example, the catalog
    // script and the three test suites (each names the package).
    assert_eq!(check_goldens(Lang::Python, "py-petstore"), 18);
}

#[test]
fn rendering_is_deterministic_and_never_writes_outside_the_project() {
    let plan: Plan = serde_json::from_str(PLAN).expect("plan parses");
    for lang in [Lang::TypeScript, Lang::Python] {
        let a = render(&plan, lang).expect("renders");
        let b = render(&plan, lang).expect("renders");
        assert_eq!(a, b);
        for f in &a {
            assert!(
                !f.path.starts_with('/') && !f.path.split('/').any(|s| s == ".." || s.is_empty()),
                "{}",
                f.path
            );
        }
    }
}

#[test]
fn a_plan_the_template_cannot_express_is_refused_by_name() {
    let mut plan: Plan = serde_json::from_str(PLAN).expect("plan parses");
    plan.tools[0].bindings[0].arg = "no_such_argument".into();
    let err = render(&plan, Lang::TypeScript).unwrap_err();
    assert!(err.contains("no_such_argument"), "{err}");

    let mut plan: Plan = serde_json::from_str(PLAN).expect("plan parses");
    plan.tools[0].auth = vec!["oauth".into()];
    assert!(render(&plan, Lang::TypeScript)
        .unwrap_err()
        .contains("oauth"));

    let mut plan: Plan = serde_json::from_str(PLAN).expect("plan parses");
    plan.server.name = "Petstore MCP".into();
    assert!(render(&plan, Lang::TypeScript).unwrap_err().contains("npm"));
}

#[test]
fn a_plan_the_python_template_cannot_express_is_refused_by_name() {
    let mut plan: Plan = serde_json::from_str(PLAN).expect("plan parses");
    plan.tools[0].input_schema["properties"]["from"] = serde_json::json!({"type": "string"});
    let err = render(&plan, Lang::Python).unwrap_err();
    assert!(err.contains("`from`") && err.contains("--lang ts"), "{err}");

    let mut plan: Plan = serde_json::from_str(PLAN).expect("plan parses");
    plan.server.name = "mcp".into();
    assert!(render(&plan, Lang::Python).unwrap_err().contains("shadows"));

    let mut plan: Plan = serde_json::from_str(PLAN).expect("plan parses");
    plan.tools[0].bindings[0].arg = "no_such_argument".into();
    assert!(render(&plan, Lang::Python)
        .unwrap_err()
        .contains("no_such_argument"));
}
