//! `lt mcp new`: a curated plan rendered as a server project. The renderer is
//! `lighttrack_mcpgen::render`; this verb lints the plan first, writes the files without
//! overwriting, and says what to run next.

use std::path::Path;

use anyhow::{anyhow, Context, Result};

use lighttrack_mcpgen::lint::{error_count, lint_plan};
use lighttrack_mcpgen::render::{self, Lang};
use lighttrack_mcpgen::{versions, Plan, PLAN_SCHEMA};

use crate::init::files::{write_file, Outcome};

pub(super) fn run(plan_path: &str, lang: &str, out: &str, force: bool) -> Result<()> {
    let lang = Lang::parse(lang).map_err(|e| anyhow!(e))?;
    let plan: Plan = serde_json::from_value(super::read_json(plan_path)?)
        .with_context(|| format!("{plan_path} is not a {PLAN_SCHEMA} file"))?;
    if plan.schema != PLAN_SCHEMA {
        return Err(anyhow!(
            "{plan_path}: `schema` is `{}`, expected `{PLAN_SCHEMA}`",
            plan.schema
        ));
    }
    let findings = lint_plan(&plan, None);
    if error_count(&findings) > 0 {
        super::lint::print(&findings);
        return Err(anyhow!(
            "{plan_path} has lint errors; fix them (`lt mcp lint {plan_path}`) before rendering"
        ));
    }
    let files = render::render(&plan, lang).map_err(|e| anyhow!("{plan_path}: {e}"))?;

    let root = Path::new(out);
    let (mut created, mut overwritten, mut skipped) = (0, 0, Vec::new());
    for f in &files {
        let path = root.join(&f.path);
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
        }
        match write_file(&path, &f.contents, force)
            .with_context(|| format!("writing {}", path.display()))?
        {
            Outcome::Created => created += 1,
            Outcome::Overwritten => overwritten += 1,
            Outcome::Skipped => skipped.push(f.path.clone()),
        }
    }
    println!(
        "rendered {} ({} tools) into {out}: {created} created, {overwritten} overwritten, {} kept",
        plan.server.name,
        plan.tools.len(),
        skipped.len()
    );
    for p in &skipped {
        println!("  kept {p} (exists; --force overwrites)");
    }
    let missing = render::not_rendered(&plan);
    if !missing.is_empty() {
        println!(
            "  not rendered: {} (this template writes tools only)",
            missing.join(", ")
        );
    }
    let (outdated, steps) = match lang {
        Lang::TypeScript => (
            "npm outdated",
            "npm ci && npm run build && npm test && npm run catalog",
        ),
        Lang::Python => (
            "pip list --outdated",
            "python -m venv .venv, activate it, pip install -e \".[test]\" && pytest && \
             python scripts/catalog.py",
        ),
    };
    if let Some(day) = versions::oldest_read_on() {
        println!("  versions pinned as read on {day}; check `{outdated}` before you ship");
    }
    println!("next: cd {out}; {steps}; then `lt mcp lint evals/mcp/tools.json`");
    Ok(())
}
