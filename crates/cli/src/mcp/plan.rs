//! `lt mcp plan`: inventory → `mcp/plan.json`, with exclusions and findings printed.

use anyhow::{anyhow, Context, Result};

use lighttrack_mcpgen::plan::heuristics::propose;
use lighttrack_mcpgen::Inventory;

pub(super) fn run(inventory: &str, out: &str) -> Result<()> {
    let inv: Inventory = serde_json::from_value(super::read_json(inventory)?)
        .with_context(|| format!("{inventory} is not a lighttrack-mcp-inventory/1 file"))?;
    if inv.schema != lighttrack_mcpgen::INVENTORY_SCHEMA {
        return Err(anyhow!(
            "{inventory}: `schema` is `{}`, expected `{}`",
            inv.schema,
            lighttrack_mcpgen::INVENTORY_SCHEMA
        ));
    }
    let plan = propose(&inv);
    super::write_json(out, &plan)?;
    println!(
        "planned {} tools, {} resource templates, {} prompts; excluded {} → {out}",
        plan.tools.len(),
        plan.resources.len(),
        plan.prompts.len(),
        plan.excluded.len()
    );
    for e in &plan.excluded {
        println!("  excluded {} ({}): {}", e.operation, e.rule, e.reason);
    }
    super::lint::print(&plan.findings);
    println!("next: curate {out} (names, descriptions, exclusions), then `lt mcp lint {out}`");
    Ok(())
}
