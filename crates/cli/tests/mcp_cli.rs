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

#[test]
fn evals_check_refuses_a_description_that_quotes_the_test() {
    let out = lt(&[
        "mcp",
        "evals",
        "check",
        "fixtures/mcp/evals/leak/lighttrack.yml",
    ]);
    let text = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(1), "{text}");
    assert_eq!(text.matches("error MF-EVAL-LEAK").count(), 2, "{text}");
    assert!(
        text.contains("leak-001") && text.contains("ord-551"),
        "{text}"
    );
    // The hand-written petstore suite carries warnings, never an error.
    let ok = lt(&[
        "mcp",
        "evals",
        "check",
        "fixtures/mcp/lighttrack.petstore.yml",
    ]);
    assert_eq!(
        ok.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&ok.stdout)
    );
}

#[test]
fn evals_init_lays_out_a_suite_that_check_refuses_until_it_is_written() {
    let dir = std::env::temp_dir().join(format!("lt-mcp-evals-{}", std::process::id()));
    let out_dir = dir.join("evals");
    std::fs::create_dir_all(&out_dir).unwrap();
    std::fs::copy(
        repo().join("fixtures/mcp/catalog.petstore.json"),
        out_dir.join("tools.json"),
    )
    .unwrap();
    let catalog = out_dir.join("tools.json");
    let init = lt(&[
        "mcp",
        "evals",
        "init",
        "--catalog",
        catalog.to_str().unwrap(),
        "--out",
        out_dir.to_str().unwrap(),
    ]);
    assert!(
        init.status.success(),
        "{}",
        String::from_utf8_lossy(&init.stderr)
    );
    let spec = std::fs::read_to_string(out_dir.join("lighttrack.yml")).unwrap();
    assert!(spec.contains("tools_file: tools.json"), "{spec}");
    let cases: Vec<serde_json::Value> = std::fs::read_to_string(out_dir.join("cases.jsonl"))
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let held = cases.iter().filter(|c| c["holdout"] == true).count();
    let negative = cases
        .iter()
        .filter(|c| c["expected"]["calls"] == serde_json::json!([]))
        .count();
    assert!(
        held * 4 >= cases.len() && negative * 10 >= cases.len(),
        "{held} {negative}"
    );
    let check = lt(&[
        "mcp",
        "evals",
        "check",
        out_dir.join("lighttrack.yml").to_str().unwrap(),
    ]);
    assert_eq!(check.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&check.stdout).contains("MF-EVAL-TODO"));
    // A second init keeps the files it would otherwise overwrite.
    std::fs::write(out_dir.join("cases.jsonl"), "mine\n").unwrap();
    let again = lt(&[
        "mcp",
        "evals",
        "init",
        "--catalog",
        catalog.to_str().unwrap(),
        "--out",
        out_dir.to_str().unwrap(),
    ]);
    assert!(again.status.success());
    assert_eq!(
        std::fs::read_to_string(out_dir.join("cases.jsonl")).unwrap(),
        "mine\n"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
