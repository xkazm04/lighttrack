//! The petstore plan rendered as TypeScript, held to committed goldens. Only the files the renderer
//! WRITES are goldened (identity, wiring, one per tool, samples, the substituted manifests); the
//! verbatim template copies are the templates themselves. `UPDATE_GOLDEN=1` rewrites the goldens.

use std::path::PathBuf;

use lighttrack_mcpgen::render::{render, template_files, Lang};
use lighttrack_mcpgen::Plan;

const PLAN: &str = include_str!("../../../fixtures/mcp/petstore.plan.json");

fn golden_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/golden/ts-petstore")
}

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

#[test]
fn the_petstore_plan_renders_as_its_goldens() {
    let plan: Plan = serde_json::from_str(PLAN).expect("plan parses");
    let files = render(&plan, Lang::TypeScript).expect("renders");
    let verbatim: Vec<&str> = template_files(Lang::TypeScript)
        .iter()
        .map(|(p, _)| *p)
        .filter(|p| !p.ends_with(".tmpl") && *p != "gitignore")
        .collect();
    let update = std::env::var("UPDATE_GOLDEN").is_ok_and(|v| v == "1");
    let mut checked = 0;
    for f in &files {
        // The lockfile is npm's output (held by versions_pinned.rs); .gitignore is a verbatim copy.
        if verbatim.contains(&f.path.as_str())
            || matches!(f.path.as_str(), "package-lock.json" | ".gitignore")
        {
            continue;
        }
        let path = golden_dir().join(golden_name(&f.path));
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
    // 8 tools + config, server, samples + package.json, README.md, .env.example.
    assert_eq!(checked, 14);
}

#[test]
fn rendering_is_deterministic_and_never_writes_outside_the_project() {
    let plan: Plan = serde_json::from_str(PLAN).expect("plan parses");
    let a = render(&plan, Lang::TypeScript).expect("renders");
    let b = render(&plan, Lang::TypeScript).expect("renders");
    assert_eq!(a, b);
    for f in &a {
        assert!(
            !f.path.starts_with('/') && !f.path.split('/').any(|s| s == ".." || s.is_empty()),
            "{}",
            f.path
        );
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
