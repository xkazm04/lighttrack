//! The `test-mcp-templates` lane: render the petstore plan, then build and test the project with its
//! own toolchain (`npm ci`, `npm run build`, `npm test`, `npm run catalog`) and hold the exported
//! catalog to the MF-* lint. Shells out and needs the network for `npm ci`, so it runs only when
//! `LIGHTTRACK_TEST_MCP_TEMPLATES=1` (the capability's command sets it); otherwise it says so and
//! passes without running anything.

use std::path::{Path, PathBuf};
use std::process::Command;

use lighttrack_mcpgen::lint::{error_count, lint_catalog};
use lighttrack_mcpgen::render::{render, Lang};
use lighttrack_mcpgen::{Plan, ToolCatalog};

const PLAN: &str = include_str!("../../../fixtures/mcp/petstore.plan.json");

fn enabled() -> bool {
    std::env::var("LIGHTTRACK_TEST_MCP_TEMPLATES").is_ok_and(|v| v == "1")
}

/// `npm` is a `.cmd` shim on Windows, which `Command` cannot start directly.
fn npm(dir: &Path, args: &[&str]) {
    let mut cmd = if cfg!(windows) {
        let mut c = Command::new("cmd");
        c.args(["/C", "npm"]);
        c
    } else {
        Command::new("npm")
    };
    let status = cmd
        .args(args)
        .current_dir(dir)
        .status()
        .unwrap_or_else(|e| panic!("npm {args:?} did not start: {e}"));
    assert!(status.success(), "npm {args:?} failed in {}", dir.display());
}

fn fresh_dir(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join("template-build")
        .join(name);
    if dir.exists() {
        std::fs::remove_dir_all(&dir).expect("clear the previous build");
    }
    std::fs::create_dir_all(&dir).expect("mkdir");
    dir
}

#[test]
fn the_rendered_typescript_server_builds_tests_and_lints_clean() {
    if !enabled() {
        eprintln!(
            "skipped: set LIGHTTRACK_TEST_MCP_TEMPLATES=1 (the test-mcp-templates capability)"
        );
        return;
    }
    let plan: Plan = serde_json::from_str(PLAN).expect("plan parses");
    let dir = fresh_dir("ts-petstore");
    for f in render(&plan, Lang::TypeScript).expect("renders") {
        let path = dir.join(&f.path);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        std::fs::write(&path, f.contents).expect("write");
    }
    npm(&dir, &["ci", "--no-audit", "--no-fund"]);
    npm(&dir, &["run", "build"]);
    npm(&dir, &["test"]);
    npm(&dir, &["run", "catalog"]);

    let raw = std::fs::read_to_string(dir.join("evals/mcp/tools.json")).expect("catalog written");
    let cat = ToolCatalog::parse(&serde_json::from_str(&raw).expect("JSON")).expect("a catalog");
    let names: Vec<&str> = cat.tools.iter().map(|t| t.name.as_str()).collect();
    let planned: Vec<&str> = plan.tools.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(names, planned, "tools/list answers in plan order");
    let findings = lint_catalog(&cat);
    assert_eq!(error_count(&findings), 0, "{findings:#?}");
}
