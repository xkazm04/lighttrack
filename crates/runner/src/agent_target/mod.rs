//! `agent` targets: run a coding harness on a task and score the patch it leaves (track residue,
//! M32 — docs/HARNESS_BENCH.md).
//!
//! A model target answers a case with text. An agent target answers it with a **change to a
//! repository**: for each `(task, target)` cell the runner makes a throwaway worktree at the case's
//! `ref`, lays the target's config files over it, runs the harness there on the case's `input`,
//! takes what changed as a patch, and removes the worktree. The patch is the cell's candidate, and
//! from there the cell is an ordinary one — judged by the rubric (an `exec` dimension applies the
//! patch in the sandbox and runs the task's check), folded, gated.
//!
//! Layout:
//! - [`workspace`] — the worktree, the config overlay, and the guarantee that both are removed.
//! - [`invoke`]    — the harness call: posture, and what a failure means.
//! - [`patch`]     — what changed, as a patch.
//! - this file     — the pre-flight (every refusal happens before a seat is spent) and the cell.

mod invoke;
mod patch;
mod workspace;

#[cfg(test)]
mod e2e;
#[cfg(test)]
mod e2e_tests;
#[cfg(test)]
pub(crate) mod fake;
#[cfg(test)]
mod refusal_tests;
#[cfg(test)]
mod tests;

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};

use lighttrack_core::{BenchTarget, BenchmarkCase, Rubric, TargetKind};
use lighttrack_engine::{Determinism, EngineConfig, EngineError, GenOutcome, SchemaEnforcement};

use crate::compare::CompareParams;
use crate::targets::ResolvedTarget;
use workspace::{ConfigSource, Workspace};

/// Wall clock one harness run may take before it is killed, unless
/// `LIGHTTRACK_AGENT_TIMEOUT_SECS` says otherwise. An agentic task is minutes, not seconds; this is
/// the ceiling for a hung one.
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(1800);

/// The ref a task's workspace starts at when the case names none.
const DEFAULT_REF: &str = "HEAD";

/// What every agent cell of a run shares, settled once by [`preflight`].
#[derive(Debug, Clone)]
pub(crate) struct AgentRun {
    /// The checkout worktrees are cut from and working-tree config is read from.
    repo: PathBuf,
    timeout: Duration,
}

/// Refuse, before anything is spent, every agent run that could not be scored; `None` when the
/// matrix has no agent target.
///
/// Each of these would otherwise be found by a cell — after a harness run had already spent seat
/// time on a patch nothing could grade.
pub(crate) fn preflight(p: &CompareParams, rubric: Option<&Rubric>) -> Result<Option<AgentRun>> {
    let agents: Vec<&BenchTarget> = p
        .targets
        .iter()
        .map(|rt| &rt.target)
        .filter(|t| t.kind.is_agent())
        .collect();
    if agents.is_empty() {
        return Ok(None);
    }
    if p.ctl.queued() {
        bail!(
            "an `agent` target cannot run from the job queue: it edits a checkout, and a worker \
             has none it was asked to use. Run it with `lt-runner bench` from the repository."
        );
    }
    if p.pairwise {
        bail!("`--pairwise` does not take `agent` targets: a patch is graded by its check, not by a game");
    }
    if p.engine.bare {
        bail!("`--bare` skips CLAUDE.md, skills and settings — the files an `agent` target tests");
    }
    for t in &agents {
        t.validate_agent()
            .map_err(|e| anyhow!("target '{}': {e}", t.display_label()))?;
    }
    // The existing rule (an `exec` dimension with no sandbox is refused by name), moved ahead of
    // the first harness run instead of being met by the first judged case.
    if let Some(d) = rubric.and_then(|r| r.dimensions.iter().find(|d| d.kind.is_exec())) {
        if p.engine.sandbox.is_none() {
            bail!(
                "rubric dimension '{}' is `exec` but this run has no sandbox configured: pass \
                 `--sandbox docker` (or `contree`). Refused before any harness run, because an \
                 `agent` target's patch could not be checked.",
                d.key
            );
        }
    }
    let start = match &p.cli.agent_repo {
        Some(dir) => PathBuf::from(dir),
        None => std::env::current_dir().context("reading the current directory")?,
    };
    let repo = workspace::toplevel(&start).map_err(|e| {
        anyhow!(
            "`agent` targets need a git checkout to cut workspaces from: {e} (see --agent-repo)"
        )
    })?;
    for (i, case) in p.cases.iter().enumerate() {
        let at = case.id.clone().unwrap_or_else(|| format!("#{}", i + 1));
        let git_ref = case.git_ref.as_deref().unwrap_or(DEFAULT_REF);
        workspace::resolve_commit(&repo, "ref", git_ref).map_err(|e| anyhow!("case {at}: {e}"))?;
        if let Some(r) = rubric {
            lighttrack_engine::rubric_with_case_env(r, case.env.as_ref())
                .map_err(|e| anyhow!("case {at}: {e}"))?;
        }
    }
    for t in &agents {
        check_config(&repo, t).map_err(|e| anyhow!("target '{}': {e}", t.display_label()))?;
    }
    println!(
        "  agent targets: {} × harness run(s) per case in throwaway worktrees of {} — edits \
         accepted inside the workspace only ({}), {} denied",
        agents.len(),
        repo.display(),
        invoke::PERMISSION_MODE,
        invoke::DENIED_TOOLS.join(" and "),
    );
    Ok(Some(AgentRun {
        repo,
        timeout: timeout_from_env(),
    }))
}

fn timeout_from_env() -> Duration {
    std::env::var("LIGHTTRACK_AGENT_TIMEOUT_SECS")
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .filter(|s| *s > 0)
        .map_or(DEFAULT_TIMEOUT, Duration::from_secs)
}

/// Every config path of `t` exists where the target says to read it from.
fn check_config(repo: &Path, t: &BenchTarget) -> std::result::Result<(), String> {
    let TargetKind::Agent {
        config, config_ref, ..
    } = &t.kind
    else {
        return Ok(());
    };
    match config_ref {
        None => match config.iter().find(|p| !repo.join(p).exists()) {
            Some(p) => Err(format!(
                "agent config `{p}` is not in the working tree of {}",
                repo.display()
            )),
            None => Ok(()),
        },
        Some(r) => {
            let sha = workspace::resolve_commit(repo, "config_ref", r)?;
            for p in config {
                let spec = format!("{sha}:{p}");
                workspace::git(repo, &["cat-file", "-e", &spec]).map_err(|_| {
                    format!("agent config `{p}` does not exist at config_ref `{r}`")
                })?;
            }
            Ok(())
        }
    }
}

/// One cell's generation, whatever the target's kind: an agent target runs the harness, every other
/// kind generates as it always did.
pub(crate) fn generate_or(
    agents: Option<&AgentRun>,
    engine: &EngineConfig,
    rt: &ResolvedTarget,
    case: &BenchmarkCase,
    pin: bool,
) -> lighttrack_engine::Result<GenOutcome> {
    if !rt.target.kind.is_agent() {
        return rt.generate(engine, &case.input, case.expected.as_deref(), pin);
    }
    let run = agents.ok_or_else(|| {
        EngineError::Other("an agent target reached a cell with no agent pre-flight".to_string())
    })?;
    generate(run, engine, &rt.target, case)
}

/// Run the harness on one task in a fresh workspace and return the patch it left.
///
/// The workspace is removed when this returns — on success, on any `?`, and on a panic — because
/// [`Workspace`] is dropped on every one of those paths.
fn generate(
    run: &AgentRun,
    engine: &EngineConfig,
    t: &BenchTarget,
    case: &BenchmarkCase,
) -> lighttrack_engine::Result<GenOutcome> {
    let TargetKind::Agent {
        config, config_ref, ..
    } = &t.kind
    else {
        return Err(EngineError::Other("not an agent target".to_string()));
    };
    let ws_err =
        |what: &str, e: String| EngineError::Other(format!("agent workspace: {what}: {e}"));
    let git_ref = case.git_ref.as_deref().unwrap_or(DEFAULT_REF);
    let commit =
        workspace::resolve_commit(&run.repo, "ref", git_ref).map_err(|e| ws_err("ref", e))?;
    let config_commit = match config_ref {
        Some(r) => Some(
            workspace::resolve_commit(&run.repo, "config_ref", r)
                .map_err(|e| ws_err("config_ref", e))?,
        ),
        None => None,
    };
    let source = match &config_commit {
        Some(sha) => ConfigSource::Commit(sha),
        None => ConfigSource::WorkingTree,
    };

    let ws = Workspace::create(&run.repo, &commit).map_err(|e| ws_err("create", e))?;
    ws.overlay(config, source)
        .map_err(|e| ws_err("config", e))?;
    let before = patch::snapshot(ws.path()).map_err(|e| ws_err("snapshot", e))?;
    let out = invoke::run(engine, t, &case.input, ws.path(), run.timeout)?;
    let after = patch::snapshot(ws.path()).map_err(|e| ws_err("snapshot", e))?;
    let patch =
        patch::between(ws.path(), &before, &after, config).map_err(|e| ws_err("diff", e))?;
    Ok(GenOutcome {
        output: patch,
        cost_usd: out.cost_usd,
        model: out.model,
        latency_ms: out.latency_ms,
        input_tokens: out.input_tokens,
        output_tokens: out.output_tokens,
        reasoning_tokens: None,
        // An agentic run exposes no sampling control at all; two runs of one task are two runs.
        determinism: Determinism::BestEffort,
        schema: SchemaEnforcement::NotRequested,
        attempts: 1,
    })
}
