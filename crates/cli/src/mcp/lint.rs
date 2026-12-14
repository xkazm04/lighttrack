//! `lt mcp lint`: the MF-* rules over a file; exits 1 on any error. With `--catalog … --write …`
//! it first converts a raw `tools/list` answer into a `lighttrack-tool-catalog/1` file.

use anyhow::{anyhow, Result};

use lighttrack_mcpgen::lint::{error_count, lint_catalog, lint_value};
use lighttrack_mcpgen::{Finding, ToolServer};

pub(super) fn run(
    file: Option<&str>,
    catalog: Option<&str>,
    write: Option<&str>,
    server: Option<&str>,
) -> Result<()> {
    let findings = match (catalog, write) {
        (Some(raw), Some(out)) => {
            let v = super::read_json(raw)?;
            let cat = lighttrack_mcpgen::catalog::read_any(
                &v,
                ToolServer {
                    name: server.unwrap_or("").to_string(),
                    version: None,
                },
            )
            .map_err(|e| anyhow!("{raw}: {e}"))?;
            super::write_json(out, &cat)?;
            println!("wrote {} tools → {out}", cat.tools.len());
            lint_catalog(&cat)
        }
        _ => {
            let path = file.ok_or_else(|| anyhow!("give a file to lint"))?;
            let (kind, f) =
                lint_value(&super::read_json(path)?).map_err(|e| anyhow!("{path}: {e}"))?;
            println!("{path}: {}", kind.as_str());
            f
        }
    };
    print(&findings);
    if error_count(&findings) > 0 {
        std::process::exit(1);
    }
    Ok(())
}

/// One line per finding, errors first, then a tally.
pub(super) fn print(findings: &[Finding]) {
    for f in findings {
        println!(
            "  {:5} {:13} {}: {}",
            f.severity.as_str(),
            f.rule,
            f.at,
            f.message
        );
    }
    let errors = error_count(findings);
    println!("{} finding(s), {} error(s)", findings.len(), errors);
}
