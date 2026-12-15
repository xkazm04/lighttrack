//! `lt mcp …`: thin wrappers over `lighttrack-mcpgen`. File in, file out; the verbs that read the
//! API (`scan --from-lighttrack`, `calls`, `report`) go through the same client as every other verb.

mod calls;
mod evals;
mod lint;
mod new;
mod plan;
mod scan;
mod skill;

use std::path::Path;

use anyhow::{Context, Result};
use serde::Serialize;

use crate::cli::{Cli, EvalsCmd, McpCmd, SkillCmd};

pub(crate) fn run(cli: &Cli, action: &McpCmd) -> Result<()> {
    match action {
        McpCmd::Scan {
            openapi,
            from_lighttrack,
            out,
        } => scan::run(cli, openapi.as_deref(), *from_lighttrack, out),
        McpCmd::Plan { inventory, out } => plan::run(inventory, out),
        McpCmd::New {
            plan,
            lang,
            out,
            force,
        } => new::run(plan, lang, out, *force),
        McpCmd::Lint {
            file,
            catalog,
            write,
            server,
        } => lint::run(
            file.as_deref(),
            catalog.as_deref(),
            write.as_deref(),
            server.as_deref(),
        ),
        McpCmd::Evals { action } => match action {
            EvalsCmd::Init {
                catalog,
                out,
                seed,
                holdout,
                plan,
                force,
                results,
            } => evals::init(&evals::InitArgs {
                catalog,
                out,
                seed: *seed,
                holdout: *holdout,
                plan: plan.as_deref(),
                force: *force,
                results: *results,
            }),
            EvalsCmd::Check { spec, holdout } => evals::check(spec, *holdout),
        },
        McpCmd::Skill { action } => match action {
            SkillCmd::Install { dir, force } => skill::install(dir, *force),
        },
        McpCmd::Calls {
            project,
            server,
            tool,
            status,
            since,
            limit,
            cursor,
        } => calls::calls(
            cli,
            &calls::CallsArgs {
                project: project.as_deref(),
                server: server.as_deref(),
                tool: tool.as_deref(),
                status: status.as_deref(),
                since: since.as_deref(),
                limit: *limit,
                cursor: cursor.as_deref(),
            },
        ),
        McpCmd::Report {
            project,
            server,
            since,
            benchmark,
        } => calls::report(
            cli,
            project.as_deref(),
            server.as_deref(),
            since.as_deref(),
            benchmark.as_deref(),
        ),
    }
}

/// Read a JSON file.
pub(crate) fn read_json(path: &str) -> Result<serde_json::Value> {
    let text = std::fs::read_to_string(path).with_context(|| format!("reading {path}"))?;
    serde_json::from_str(&text).with_context(|| format!("{path} is not valid JSON"))
}

/// Write `v` as pretty JSON (trailing newline), creating the parent directory.
pub(crate) fn write_json<T: Serialize>(path: &str, v: &T) -> Result<()> {
    if let Some(dir) = Path::new(path)
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
    {
        std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    }
    std::fs::write(path, serde_json::to_string_pretty(v)? + "\n")
        .with_context(|| format!("writing {path}"))
}
