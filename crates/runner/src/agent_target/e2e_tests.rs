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
            .find(|r| r["agent"]["label"] == l)
            .unwrap_or_else(|| panic!("no run for {l}"))
    };
    // Each run is keyed by what its target IS: harness, config digest, model. The spec's label is
    // kept for the reader; the two configs carry two digests.
    let (tree, pinned) = (by_label("tree"), by_label("pinned"));
    for r in [tree, pinned] {
        let digest = r["agent"]["config_digest"].as_str().expect("digest");
        assert_eq!(digest.len(), 12, "{r}");
        assert_eq!(
            r["agent"]["identity"],
            format!("agent:claude-code@{digest}")
        );
        assert_eq!(r["target"], format!("agent:claude-code@{digest}/sonnet"));
        assert_eq!(r["prompt_label"], r["agent"]["label"]);
        assert_eq!(r["not_run"], 0, "{r}");
    }
    assert_ne!(
        tree["agent"]["config_digest"],
        pinned["agent"]["config_digest"]
    );
    assert_eq!(tree["agent"]["config_ref"], Value::Null);
    assert_eq!(pinned["agent"]["config_ref"], pinned_at.as_str());
    assert_eq!(pinned["agent"]["config_commit"], pinned_at.as_str());
    let passes = |r: &Value| {
        r["cases"]
            .as_array()
            .expect("cases")
            .iter()
            .filter(|c| c["pass"] == true)
            .count()
    };
    assert_eq!(passes(pinned), 3);
    assert_eq!(
        passes(tree),
        2,
        "the strict task fails the rewritten config"
    );

    // The paired verdict: the two configs against each other, on the three tasks both ran.
    let matrix = &posted(&ran.posts, "/v1/benchmarks/bid/matrices")[0];
    let best = &matrix["summary"]["best"];
    assert_eq!(best["label"], pinned["target"], "{best}");
    assert_eq!(best["runner_up"], tree["target"], "{best}");
    assert_eq!(best["n_cases"], 3, "{best}");
    assert_eq!(best["cases_dropped"], 0, "{best}");
    assert!(best["p_value"].is_number(), "{best}");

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
        assert!(
            j.candidate.ends_with('\n'),
            "a patch is written as it is: a trimmed one does not apply"
        );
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
    // How often the config disagreed with itself, per task and for the run.
    assert_eq!(runs[0]["report"]["cases"][0]["gen_agreement"], 1.0);
    assert_eq!(runs[0]["report"]["agreement"], 1.0);
    assert_eq!(ran.sandbox.jobs.lock().unwrap().len(), 2);
    assert_eq!(
        posted(&ran.posts, "/v1/scores").len(),
        1,
        "one score per cell, over both draws"
    );
    assert_nothing_left(&fx, 2);
}

/// A spent seat on task 2 is not a failed task. Two configs, three tasks: each target's report
/// says `not_run: 2` (the call that met the limit and the task never started), neither is an
/// errored case, no score is written for them, and the test between the two configs is left with
/// the one task both ran. Every workspace — the one the seat stopped in included — is removed.
#[test]
fn a_spent_seat_leaves_cells_not_run_instead_of_failed() {
    let fx = Fixture::new();
    let pinned_at = fx.git(&["rev-parse", "HEAD"]).trim().to_string();
    fx.write("CLAUDE.md", "WORKING-TREE config\n");
    let cases = [
        task("t1", "task one", "plain"),
        task("t2", &format!("task two {SEAT_STOP}"), "plain"),
        task("t3", "task three", "plain"),
    ];
    let targets = [agent("tree", None), agent("pinned", Some(&pinned_at))];
    let ran = run(&fx, &targets, &cases, 1, 1);
    assert_eq!(
        ran.status.expect("the run completes"),
        "partial",
        "a run with cells that did not run is not a finished comparison"
    );
    let runs = posted(&ran.posts, "/v1/benchmark-runs");
    assert_eq!(runs.len(), 2);
    for r in &runs {
        let report = &r["report"];
        assert_eq!(report["target_kind"], "agent");
        assert_eq!(report["not_run"], 2, "{report}");
        assert_eq!(report["errored_cases"], 0, "not a failure: {report}");
        assert_eq!(report["skipped_cases"], 2, "{report}");
        assert_eq!(report["latched_cases"], 1, "task three: {report}");
        assert_eq!(report["partial"], true, "{report}");
        assert_eq!(report["verdict"], "partial", "{report}");
        assert_eq!(
            report["budget_halted"], false,
            "a spent seat is not a spent budget: {report}"
        );
        assert!(report["exhausted"].is_object(), "{report}");
        assert_eq!(r["n_cases"], 1, "judged on task one only: {r}");
        let logged = report["cases"].as_array().expect("cases");
        assert_eq!(logged.len(), 1, "{report}");
        assert_eq!(logged[0]["case"], 1);
    }
    let scores = posted(&ran.posts, "/v1/scores");
    assert_eq!(scores.len(), 2, "task one, once per config: {scores:?}");
    assert!(scores
        .iter()
        .all(|s| s["case_index"] == 1 && s["pass"] == true));
    assert_eq!(
        ran.sandbox.jobs.lock().unwrap().len(),
        2,
        "no check ran for an absent patch"
    );
    // The paired n dropped from three to the one task both configs ran — too few to test, and the
    // summary says so rather than reporting a result over the full count.
    let summary = &posted(&ran.posts, "/v1/benchmarks/bid/matrices")[0]["summary"];
    assert_ne!(summary["best"]["n_cases"], 3, "{summary}");
    assert!(
        summary["best"]["n_cases"].as_u64().is_some_and(|n| n <= 1),
        "{summary}"
    );
    for row in summary["targets"].as_array().expect("rows") {
        assert_eq!(row["not_run"], 2, "{row}");
        assert_eq!(row["errored"], 0, "{row}");
    }
    // Tasks one and two each got a workspace per config; task three was never started.
    assert_nothing_left(&fx, 4);
}
