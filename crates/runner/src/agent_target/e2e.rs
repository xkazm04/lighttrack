//! What the agent-target end-to-end tests share: the offline API, the fixture's targets and tasks,
//! and one `run_compare` over them with the fake harness and the stub sandbox.

use std::sync::Arc;

use clap::Parser;
use serde_json::{json, Value};

use lighttrack_core::{Benchmark, BenchmarkCase};
use lighttrack_engine::{EngineConfig, SandboxRunner};

use super::fake::{Fixture, StubSandbox};
use crate::cli::Cli;
use crate::compare::stub::{serve_with, Posts};
use crate::compare::{run_compare, CompareParams};
use crate::runctl::RunControl;
use crate::targets::ResolvedTarget;

pub(super) fn rubric() -> Value {
    json!({
        "id": "rub", "project_id": "p", "name": "tasks", "threshold": 1.0,
        "dimensions": [{
            "key": "check", "description": "the task's check passes", "kind": "exec",
            "check": { "image": "lt-harness-fixture:v1", "write": "/work/patch.diff",
                       "cmd": "sh /fixture/check.sh", "env": { "SUITE": "unit" } },
        }],
    })
}

/// A loopback API that serves `rubric` and the benchmark's earlier runs, and records every POST.
pub(super) fn api(posts: Posts, rubric: Value, history: Vec<Value>) -> String {
    serve_with(Arc::new(move |method, path, body| match (method, path) {
        ("GET", "/v1/rubrics/rub") => (200, rubric.clone()),
        ("GET", "/v1/benchmarks/bid/runs") => (200, json!(history)),
        ("GET", _) => (200, json!([])),
        ("POST", p) => {
            posts.lock().unwrap().push((p.to_string(), body.clone()));
            (200, json!({}))
        }
        _ => (200, Value::Null),
    }))
}

pub(super) fn bench() -> Benchmark {
    serde_json::from_value(json!({
        "id": "bid", "project_id": "p", "name": "harness", "rubric": "r",
        "judge_model": "haiku", "rubric_id": "rub",
    }))
    .expect("benchmark")
}

pub(super) fn agent(label: &str, config_ref: Option<&str>) -> ResolvedTarget {
    let mut kind = json!({ "type": "agent", "harness": "claude-code", "config": ["CLAUDE.md"] });
    if let Some(r) = config_ref {
        kind["config_ref"] = json!(r);
    }
    ResolvedTarget::literal(
        serde_json::from_value(json!({
            "provider": "claude", "model": "sonnet", "label": label, "kind": kind,
        }))
        .expect("target"),
    )
}

pub(super) fn task(id: &str, input: &str, env_task: &str) -> BenchmarkCase {
    serde_json::from_value(json!({
        "id": id, "input": input, "ref": "HEAD", "env": { "TASK": env_task },
    }))
    .expect("case")
}

pub(super) struct Ran {
    pub(super) posts: Posts,
    pub(super) sandbox: Arc<StubSandbox>,
    pub(super) status: anyhow::Result<String>,
}

pub(super) fn run(
    fx: &Fixture,
    targets: &[ResolvedTarget],
    cases: &[BenchmarkCase],
    gen_samples: u32,
    jobs: usize,
) -> Ran {
    run_after(fx, targets, cases, gen_samples, jobs, Vec::new())
}

/// [`run`], against an API that already holds `history` — the runs an earlier `run` posted.
pub(super) fn run_after(
    fx: &Fixture,
    targets: &[ResolvedTarget],
    cases: &[BenchmarkCase],
    gen_samples: u32,
    jobs: usize,
    history: Vec<Value>,
) -> Ran {
    let posts: Posts = Arc::default();
    let base = api(posts.clone(), rubric(), history);
    let repo = fx.repo().to_string_lossy().into_owned();
    let cli = Cli::parse_from(["lt-runner", "--base", &base, "--agent-repo", &repo, "serve"]);
    let http = crate::http::client().expect("client");
    let sandbox = Arc::new(StubSandbox::default());
    let engine = EngineConfig {
        claude_bin: fx.harness(),
        sandbox: Some(sandbox.clone() as Arc<dyn SandboxRunner>),
        ..Default::default()
    };
    let ctl = RunControl::inert();
    let status = run_compare(CompareParams {
        cli: &cli,
        http: &http,
        engine: &engine,
        bench: &bench(),
        cases,
        targets,
        samples: 1,
        gen_samples,
        pairwise: false,
        jobs,
        report_extra: None,
        ctl: &ctl,
        store_answers: true,
    });
    Ran {
        posts,
        sandbox,
        status,
    }
}

pub(super) fn posted(posts: &Posts, path: &str) -> Vec<Value> {
    posts
        .lock()
        .unwrap()
        .iter()
        .filter(|(p, _)| p == path)
        .map(|(_, b)| b.clone())
        .collect()
}

/// Every workspace a harness ran in is gone, and git knows of no worktree but the repository.
pub(super) fn assert_nothing_left(fx: &Fixture, runs: usize) {
    let ran = fx.runs();
    assert_eq!(ran.len(), runs, "one workspace per harness run: {ran:?}");
    for ws in &ran {
        assert!(!ws.exists(), "{} was left behind", ws.display());
        assert!(!ws.parent().expect("root").exists(), "{ws:?}");
    }
    assert_eq!(fx.worktrees(), 1, "git still lists a workspace");
}
