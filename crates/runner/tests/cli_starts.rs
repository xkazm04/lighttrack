//! The built `lt-runner` starts.
//!
//! Every unit test in this crate calls a command's function directly, so none of them runs the
//! process's own entry point — and an unoptimised build of the command dispatch once needed more
//! stack than a Windows main thread has, which made every invocation of a debug binary die before
//! it had parsed `--version`, with the whole suite green. This runs the binary.

use std::process::Command;

fn run(args: &[&str]) -> (bool, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_lt-runner"))
        .args(args)
        .output()
        .expect("lt-runner runs");
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).to_string(),
        String::from_utf8_lossy(&out.stderr).to_string(),
    )
}

#[test]
fn the_binary_parses_its_arguments_and_exits_cleanly() {
    let (ok, stdout, stderr) = run(&["--version"]);
    assert!(ok, "lt-runner --version failed: {stderr}");
    assert!(stdout.starts_with("lt-runner "), "{stdout}");

    let (ok, stdout, stderr) = run(&["spec", "--help"]);
    assert!(ok, "lt-runner spec --help failed: {stderr}");
    for verb in ["propose", "apply", "explain"] {
        assert!(
            stdout.contains(verb),
            "spec --help does not list {verb}: {stdout}"
        );
    }
}

/// `--cases` is a real flag of the real binary, and the combinations a targeted re-run cannot mean
/// are refused by the parser — before a key is read or a request is made.
#[test]
fn bench_takes_cases_and_refuses_what_a_targeted_rerun_cannot_be() {
    let (ok, stdout, stderr) = run(&["bench", "--help"]);
    assert!(ok, "lt-runner bench --help failed: {stderr}");
    assert!(stdout.contains("--cases"), "{stdout}");

    for args in [
        &["bench", "--benchmark", "b", "--cases", "3,7", "--pairwise"][..],
        &[
            "bench",
            "--benchmark",
            "b",
            "--cases",
            "3,7",
            "--batch",
            "4",
        ],
        &[
            "bench",
            "--spec",
            "x.yml",
            "--cases",
            "3,7",
            "--write-baseline",
            "b.json",
        ],
    ] {
        let (ok, _, stderr) = run(args);
        assert!(!ok, "{args:?} was accepted");
        assert!(
            stderr.contains("--cases") && stderr.contains("cannot be used with"),
            "{args:?}: {stderr}"
        );
    }
}

/// Whole-trace judging and failure modes (M34): the offline form is all of its files or none, so
/// a run that was meant to stay off the API cannot half become one that is not.
#[test]
fn failures_lists_its_verbs_and_refuses_half_an_offline_run() {
    let (ok, stdout, stderr) = run(&["failures", "--help"]);
    assert!(ok, "lt-runner failures --help failed: {stderr}");
    assert!(
        stdout.contains("propose") && stdout.contains("tag"),
        "{stdout}"
    );
    // One call a trace: an unnamed model must be the cheap one, never the global judge.
    let (_, help, _) = run(&["failures", "tag", "--help"]);
    assert!(help.contains("[default: haiku]"), "{help}");
    let propose = ["failures", "propose", "--project", "p", "--name", "n"];
    let tag = ["failures", "tag", "--project", "p"];
    for (base, extra) in [
        (&propose[..], &["--from-file", "t.jsonl"][..]),
        (&propose[..], &["--random-share", "1.5"]),
        (&tag[..], &["--from-file", "t.jsonl", "--out", "o.jsonl"]),
        (&tag[..], &["--taxonomy-file", "x.json"]),
    ] {
        let args = [base, extra].concat();
        let (ok, _, stderr) = run(&args);
        assert!(!ok, "{args:?} was accepted");
        assert!(
            stderr.contains("Usage") || stderr.contains("invalid value"),
            "{args:?}: {stderr}"
        );
    }
}
