//! Where an agent target cannot run, it is refused by name — and before a harness run, so no
//! seat is spent on a patch nothing could score.

use std::sync::Arc;

use clap::Parser;

use lighttrack_engine::EngineConfig;

use super::e2e::{agent, api, assert_nothing_left, bench, posted, rubric, run, task, Ran};
use super::fake::Fixture;
use crate::cli::Cli;
use crate::compare::stub::Posts;
use crate::compare::{run_compare, CompareParams};
use crate::runctl::RunControl;

/// Every refusal comes before the first harness run: no workspace is created, no seat is spent.
#[test]
fn what_cannot_be_scored_is_refused_before_a_harness_runs() {
    let fx = Fixture::new();
    let good = [agent("pinned", None)];
    let cases = [task("t1", "task one", "plain")];
    let refused = |ran: Ran, needle: &str| {
        let e = format!("{:#}", ran.status.expect_err(needle));
        assert!(e.contains(needle), "wanted `{needle}` in: {e}");
        assert!(posted(&ran.posts, "/v1/scores").is_empty());
    };

    // A case whose ref names no commit.
    let mut bad_ref = cases.clone();
    bad_ref[0].git_ref = Some("no-such-tag".into());
    refused(
        run(&fx, &good, &bad_ref, 1, 1),
        "case t1: `ref` = `no-such-tag`",
    );
    // A config file that is not there, in the working tree and at a config_ref.
    let mut missing = agent("pinned", None);
    if let lighttrack_core::TargetKind::Agent { config, .. } = &mut missing.target.kind {
        config.push("AGENTS.md".into());
    }
    refused(
        run(&fx, std::slice::from_ref(&missing), &cases, 1, 1),
        "agent config `AGENTS.md` is not in the working tree",
    );
    if let lighttrack_core::TargetKind::Agent { config_ref, .. } = &mut missing.target.kind {
        *config_ref = Some("HEAD".into());
    }
    refused(
        run(&fx, std::slice::from_ref(&missing), &cases, 1, 1),
        "agent config `AGENTS.md` does not exist at config_ref `HEAD`",
    );
    // A credential-shaped name in a case's env never reaches a sandbox.
    let mut leaky = cases.clone();
    leaky[0].env = Some([("API_KEY".to_string(), "x".to_string())].into());
    refused(
        run(&fx, &good, &leaky, 1, 1),
        "`API_KEY`, whose name looks like a credential",
    );
    // A harness this build does not drive, however it got into a stored matrix.
    let mut other = agent("pinned", None);
    if let lighttrack_core::TargetKind::Agent { harness, .. } = &mut other.target.kind {
        *harness = "codex".into();
    }
    refused(
        run(&fx, std::slice::from_ref(&other), &cases, 1, 1),
        "harness `codex` is not one this build drives",
    );

    assert_nothing_left(&fx, 0);
}

/// The existing rule — an `exec` dimension with no `--sandbox` is refused by name — holds for an
/// agent target, and holds *before* the harness runs rather than at the first judged case.
#[test]
fn an_agent_target_with_an_exec_rubric_and_no_sandbox_is_refused_by_name() {
    let fx = Fixture::new();
    let posts: Posts = Arc::default();
    let base = api(posts.clone(), rubric(), Vec::new());
    let repo = fx.repo().to_string_lossy().into_owned();
    let cli = Cli::parse_from(["lt-runner", "--base", &base, "--agent-repo", &repo, "serve"]);
    assert!(cli.sandbox.is_none(), "no --sandbox was passed");
    let http = crate::http::client().expect("client");
    let engine = EngineConfig {
        claude_bin: fx.harness(),
        sandbox: crate::sandbox::from_cli(&cli),
        ..Default::default()
    };
    let targets = [agent("pinned", None)];
    let cases = [task("t1", "task one", "plain")];
    let bench = bench();
    let params = |ctl, pairwise| CompareParams {
        cli: &cli,
        http: &http,
        engine: &engine,
        bench: &bench,
        cases: &cases,
        targets: &targets,
        samples: 1,
        gen_samples: 1,
        pairwise,
        jobs: 1,
        report_extra: None,
        ctl,
        store_answers: true,
    };
    let inert = RunControl::inert();
    let e = format!(
        "{:#}",
        run_compare(params(&inert, false)).expect_err("no sandbox")
    );
    assert!(e.contains("rubric dimension 'check' is `exec`"), "{e}");
    assert!(e.contains("--sandbox docker"), "{e}");

    // Two more places an agent target cannot run, each named.
    let e = format!(
        "{:#}",
        run_compare(params(&inert, true)).expect_err("pairwise")
    );
    assert!(
        e.contains("`--pairwise` does not take `agent` targets"),
        "{e}"
    );
    let queued = RunControl::for_job(&cli, &http, "job-1");
    let e = format!(
        "{:#}",
        run_compare(params(&queued, false)).expect_err("queued")
    );
    assert!(e.contains("cannot run from the job queue"), "{e}");

    assert!(posts.lock().unwrap().is_empty(), "nothing was posted");
    assert_nothing_left(&fx, 0);
}
