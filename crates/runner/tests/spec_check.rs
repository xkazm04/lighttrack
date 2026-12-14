//! `lt-runner spec check` as a user runs it: the real binary over the checked-in fixtures, with
//! the API base *and* the OpenAI base pointed at a listener that counts connections — the check
//! must prove a suite's sensitivity without a single request to either.

use std::net::TcpListener;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use serde_json::Value;

fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/mcp")
}

/// A loopback listener that only counts who connects.
fn counter() -> (String, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let base = format!("http://{}", listener.local_addr().expect("addr"));
    let hits = Arc::new(AtomicUsize::new(0));
    let h = hits.clone();
    std::thread::spawn(move || {
        for _conn in listener.incoming().flatten() {
            h.fetch_add(1, Ordering::SeqCst);
        }
    });
    (base, hits)
}

/// Run `spec check` on `spec`, returning the process output and the parsed report.
fn check(spec: &str, tag: &str) -> (Output, Value, usize) {
    let (base, hits) = counter();
    let report =
        std::env::temp_dir().join(format!("lt-spec-check-{tag}-{}.json", std::process::id()));
    let out = Command::new(env!("CARGO_BIN_EXE_lt-runner"))
        .current_dir(std::env::temp_dir())
        .env("OPENAI_API_KEY", "test-key-not-real")
        .env("LIGHTTRACK_OPENAI_BASE", &base)
        .args(["--base", &base, "spec", "check", "--spec"])
        .arg(fixtures().join(spec))
        .arg("--report")
        .arg(&report)
        .output()
        .expect("spawn lt-runner");
    let text = std::fs::read_to_string(&report).unwrap_or_else(|_| {
        panic!(
            "no report written\nstdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        )
    });
    let _ = std::fs::remove_file(&report);
    let r: Value = serde_json::from_str(&text).expect("report JSON");
    (out, r, hits.load(Ordering::SeqCst))
}

#[test]
fn the_fixture_suite_kills_every_mutant_with_zero_requests() {
    let (out, r, hits) = check("lighttrack.petstore.yml", "ok");
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
    assert_eq!(hits, 0, "spec check must not touch the API or a model");
    assert_eq!(r["schema"], "lighttrack-spec-check/1");
    let by = &r["mutation"]["by_operator"];
    for op in [
        "tool_swap",
        "arg_drop",
        "arg_perturb",
        "no_call",
        "spurious_call",
    ] {
        let n = by[op]["n"].as_u64().unwrap();
        assert!(n > 0, "{op} produced no mutants");
        assert_eq!(by[op]["killed"].as_u64(), Some(n), "{op}");
    }
    assert_eq!(r["mutation"]["blind"], serde_json::json!([]));
}

#[test]
fn an_any_argument_makes_arg_perturb_blind_and_names_the_case() {
    let (out, r, hits) = check("spec-check/blind.yml", "blind");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(4), "{stdout}");
    assert_eq!(hits, 0);
    assert_eq!(r["mutation"]["blind"], serde_json::json!(["arg_perturb"]));
    let survivors = r["mutation"]["by_operator"]["arg_perturb"]["survivors"]
        .as_array()
        .unwrap();
    assert_eq!(survivors.len(), 1);
    assert_eq!(survivors[0]["case"], "pet-101");
    assert!(
        stdout.contains("BLIND") && stdout.contains("pet-101"),
        "{stdout}"
    );
}
