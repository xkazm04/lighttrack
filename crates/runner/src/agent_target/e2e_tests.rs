//! Agent targets end to end, offline: `run_compare` over a fixture repository, with the fake
//! harness standing in for the CLI and a stub standing in for the sandbox. Everything between —
//! the pre-flight, the worktrees, the overlay, the seam's spawn, the patch, the case `env`, the
//! `exec` verdict, the posted scores and run reports — is the real code.

use serde_json::Value;

use super::e2e::{agent, assert_nothing_left, posted, run, task};
use super::fake::{Fixture, SEAT_STOP};

/// 3 tasks × 2 configs. `tree` reads CLAUDE.md from the working tree (an uncommitted, large
/// rewrite); `pinned` reads it from the commit. The stub check fails `TASK=strict` unless the
/// patch carries the committed config — so the two configs get different verdicts on one task.
#[test]
fn three_tasks_two_configs_are_run_scored_and_cleaned_up() {
    let fx = Fixture::new();
    let pinned_at = fx.git(&["rev-parse", "HEAD"]).trim().to_string();
    // Larger than the stored-answer cap, so the stored copy is cut and the scored one is not.
    fx.write(
        "CLAUDE.md",
        &format!("WORKING-TREE config\n{}", "padding line\n".repeat(800)),
    );
    let targets = [agent("tree", None), agent("pinned", Some(&pinned_at))];
    let cases = [
        task("t1", "task one: add a third line", "plain"),
        task("t2", "task two: rename the module", "plain"),
        task("t3", "task three: the strict one", "strict"),
    ];
    let ran = run(&fx, &targets, &cases, 1, 2);
    ran.status.expect("the run completes");

    // The report: one run per target, each an `agent` run with a verdict.
    let runs = posted(&ran.posts, "/v1/benchmark-runs");
    assert_eq!(runs.len(), 2);
    for r in &runs {
        let report = &r["report"];
        assert_eq!(report["target_kind"], "agent", "{report}");
        assert!(report["verdict"].is_string(), "{report}");
        assert_eq!(report["errored_cases"], 0, "{report}");
    }
    let by_label = |l: &str| {
        runs.iter()
            .map(|r| &r["report"])
            .find(|r| r["target"] == l)
            .unwrap_or_else(|| panic!("no run for {l}"))
    };
    let passes = |r: &Value| {
        r["cases"]
            .as_array()
            .expect("cases")
            .iter()
            .filter(|c| c["pass"] == true)
            .count()
    };
    assert_eq!(passes(by_label("pinned")), 3);
    assert_eq!(
        passes(by_label("tree")),
        2,
        "the strict task fails the rewritten config"
    );

    // The scores: six, each carrying the patch it was scored on.
    let scores = posted(&ran.posts, "/v1/scores");
    assert_eq!(scores.len(), 6);
    let mut stored_cut = 0;
    for s in &scores {
        let cand = &s["detail"]["candidate"];
        let text = cand["text"].as_str().expect("the patch is on the score");
        assert!(
            text.starts_with("diff --git a/applied.txt b/applied.txt"),
            "{text}"
        );
        assert!(
            !text.contains("a/CLAUDE.md"),
            "the overlay is not the harness's change"
        );
        if cand["truncated"] == true {
            stored_cut += 1;
            assert!(text.contains("WORKING-TREE config"));
        } else {
            // A whole patch: the canned edit, the prompt and the argv the harness was given.
            assert!(text.contains("+GOOD config"), "{text}");
            assert!(text.contains("+edited by the harness"), "{text}");
            assert!(
                text.contains("task "),
                "the case input reached the harness: {text}"
            );
            assert!(text.contains("--permission-mode acceptEdits"), "{text}");
            assert!(text.contains("--disallowedTools Bash PowerShell"), "{text}");
            assert!(!text.contains("bypassPermissions"), "{text}");
        }
    }
    assert_eq!(
        stored_cut, 3,
        "the working-tree config's patches exceed the stored cap"
    );

    // The sandbox: six jobs, each handed the FULL patch and the case's env over the rubric's.
    let jobs = ran.sandbox.jobs.lock().unwrap().clone();
    assert_eq!(jobs.len(), 6);
    for j in &jobs {
        assert_eq!(j.guest_path, "/work/patch.diff");
        assert_eq!(j.env.get("SUITE").map(String::as_str), Some("unit"));
        assert!(j.env.contains_key("TASK"), "{:?}", j.env);
        assert!(j.candidate.contains("+edited by the harness"));
    }
    assert_eq!(jobs.iter().filter(|j| j.env["TASK"] == "strict").count(), 2);
    assert_eq!(
        jobs.iter().filter(|j| j.candidate.len() > 8192).count(),
        3,
        "scored on the whole patch, not the stored 8192 characters"
    );

    assert_nothing_left(&fx, 6);
}

/// `--gen-samples 2`: the same config runs each task twice, in two workspaces, and both patches
/// are checked — how often a config disagrees with itself is a number the run can print.
#[test]
fn gen_samples_runs_the_harness_again_in_a_fresh_workspace() {
    let fx = Fixture::new();
    let ran = run(
        &fx,
        &[agent("pinned", None)],
        &[task("t1", "task one", "plain")],
        2,
        1,
    );
    ran.status.expect("the run completes");
    let runs = posted(&ran.posts, "/v1/benchmark-runs");
    assert_eq!(runs[0]["report"]["gen_samples"], 2, "{}", runs[0]["report"]);
    assert_eq!(runs[0]["report"]["cases"][0]["n_candidates"], 2);
    assert_eq!(ran.sandbox.jobs.lock().unwrap().len(), 2);
    assert_eq!(
        posted(&ran.posts, "/v1/scores").len(),
        1,
        "one score per cell, over both draws"
    );
    assert_nothing_left(&fx, 2);
}

/// A spent seat on task 2 is not a failed task: no score is written for it, the target stops
/// being dispatched, and the workspace it stopped in is still removed.
#[test]
fn a_spent_seat_stops_the_target_without_scoring_the_task_as_failed() {
    let fx = Fixture::new();
    let cases = [
        task("t1", "task one", "plain"),
        task("t2", &format!("task two {SEAT_STOP}"), "plain"),
        task("t3", "task three", "plain"),
    ];
    let ran = run(&fx, &[agent("pinned", None)], &cases, 1, 1);
    ran.status.expect("the run completes");
    let report = &posted(&ran.posts, "/v1/benchmark-runs")[0]["report"];
    assert_eq!(report["target_kind"], "agent");
    assert_eq!(report["partial"], true, "{report}");
    assert_eq!(
        report["errored_cases"], 1,
        "the cell the seat stopped: {report}"
    );
    assert_eq!(
        report["skipped_cases"], 1,
        "the cell never started: {report}"
    );
    assert_eq!(
        report["budget_halted"], false,
        "a spent seat is not a spent budget: {report}"
    );
    assert_eq!(
        posted(&ran.posts, "/v1/scores").len(),
        1,
        "only task one was scored"
    );
    assert_eq!(
        ran.sandbox.jobs.lock().unwrap().len(),
        1,
        "no check ran for an absent patch"
    );
    // Task one and task two each got a workspace; task three was never started.
    assert_nothing_left(&fx, 2);
}
