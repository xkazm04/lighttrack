//! `lt mcp` run as a process: the exit code is the contract a CI step branches on.

use std::path::PathBuf;
use std::process::Command;

fn repo() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn lt(args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_lt"))
        .args(args)
        .current_dir(repo())
        .output()
        .expect("run lt")
}

#[test]
fn lint_exits_1_on_a_secret_minting_tool_and_0_on_a_clean_plan() {
    let bad = lt(&["mcp", "lint", "fixtures/mcp/lint/sec01.plan.json"]);
    assert_eq!(
        bad.status.code(),
        Some(1),
        "{}",
        String::from_utf8_lossy(&bad.stdout)
    );
    assert!(String::from_utf8_lossy(&bad.stdout).contains("MF-SEC-01"));
    let good = lt(&["mcp", "lint", "fixtures/mcp/petstore.plan.json"]);
    assert_eq!(
        good.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&good.stdout)
    );
}

#[test]
fn scan_then_plan_writes_both_files() {
    let dir = std::env::temp_dir().join(format!("lt-mcp-cli-{}", std::process::id()));
    let inv = dir.join("inventory.json");
    let plan = dir.join("plan.json");
    let out = lt(&[
        "mcp",
        "scan",
        "--openapi",
        "fixtures/mcp/petstore.openapi.yaml",
        "--out",
        inv.to_str().unwrap(),
    ]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let out = lt(&[
        "mcp",
        "plan",
        inv.to_str().unwrap(),
        "--out",
        plan.to_str().unwrap(),
    ]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let p: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&plan).unwrap()).unwrap();
    assert_eq!(p["schema"], "lighttrack-mcp-plan/1");
    let _ = std::fs::remove_dir_all(&dir);
}
