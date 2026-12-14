//! The `test-mcp-templates` lane: render the petstore plan in each language, then build and test the
//! project with its own toolchain (TypeScript: `npm ci`, `npm run build`, `npm test`, `npm run
//! catalog`; Python: a fresh venv, `pip install -e .[test]`, `pytest`, `scripts/catalog.py`) and hold
//! the exported catalog to the MF-* lint. Shells out and needs the network to install, so it runs
//! only when `LIGHTTRACK_TEST_MCP_TEMPLATES=1` (the capability's command sets it); otherwise it says
//! so and passes without running anything. `LIGHTTRACK_PYTHON` names the interpreter (default
//! `python` on Windows, `python3` elsewhere; 3.10 or newer).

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

/// Write `lang`'s rendering of the petstore plan into a fresh directory.
fn render_into(plan: &Plan, lang: Lang, name: &str) -> PathBuf {
    let dir = fresh_dir(name);
    for f in render(plan, lang).expect("renders") {
        let path = dir.join(&f.path);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        std::fs::write(&path, f.contents).expect("write");
    }
    dir
}

/// The exported catalog lists the plan's tools in order and lints with zero errors.
fn check_catalog(plan: &Plan, dir: &Path) {
    let raw = std::fs::read_to_string(dir.join("evals/mcp/tools.json")).expect("catalog written");
    let cat = ToolCatalog::parse(&serde_json::from_str(&raw).expect("JSON")).expect("a catalog");
    let names: Vec<&str> = cat.tools.iter().map(|t| t.name.as_str()).collect();
    let planned: Vec<&str> = plan.tools.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(names, planned, "tools/list answers in plan order");
    let findings = lint_catalog(&cat);
    assert_eq!(error_count(&findings), 0, "{findings:#?}");
}

fn skipped() -> bool {
    if enabled() {
        return false;
    }
    eprintln!("skipped: set LIGHTTRACK_TEST_MCP_TEMPLATES=1 (the test-mcp-templates capability)");
    true
}

#[test]
fn the_rendered_typescript_server_builds_tests_and_lints_clean() {
    if skipped() {
        return;
    }
    let plan: Plan = serde_json::from_str(PLAN).expect("plan parses");
    let dir = render_into(&plan, Lang::TypeScript, "ts-petstore");
    npm(&dir, &["ci", "--no-audit", "--no-fund"]);
    npm(&dir, &["run", "build"]);
    npm(&dir, &["test"]);
    npm(&dir, &["run", "catalog"]);
    check_catalog(&plan, &dir);
}

fn run(program: &Path, dir: &Path, args: &[&str]) {
    let status = Command::new(program)
        .args(args)
        .current_dir(dir)
        .status()
        .unwrap_or_else(|e| panic!("{} {args:?} did not start: {e}", program.display()));
    assert!(
        status.success(),
        "{} {args:?} failed in {}",
        program.display(),
        dir.display()
    );
}

#[test]
fn the_rendered_python_server_installs_tests_and_lints_clean() {
    if skipped() {
        return;
    }
    let plan: Plan = serde_json::from_str(PLAN).expect("plan parses");
    let dir = render_into(&plan, Lang::Python, "py-petstore");
    let python = std::env::var("LIGHTTRACK_PYTHON")
        .unwrap_or_else(|_| if cfg!(windows) { "python" } else { "python3" }.into());
    run(Path::new(&python), &dir, &["-m", "venv", ".venv"]);
    let venv = if cfg!(windows) {
        dir.join(".venv/Scripts/python.exe")
    } else {
        dir.join(".venv/bin/python")
    };
    run(
        &venv,
        &dir,
        &[
            "-m",
            "pip",
            "install",
            "--disable-pip-version-check",
            "-q",
            "-e",
            ".[test]",
        ],
    );
    run(&venv, &dir, &["-m", "pytest", "-q"]);
    run(&venv, &dir, &["scripts/catalog.py"]);
    check_catalog(&plan, &dir);
}
