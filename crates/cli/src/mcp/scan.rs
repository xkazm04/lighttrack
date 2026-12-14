//! `lt mcp scan`: OpenAPI → `mcp/inventory.json`.

use anyhow::{anyhow, bail, Context, Result};

use crate::cli::Cli;
use crate::http::{client, url};

pub(super) fn run(
    cli: &Cli,
    openapi: Option<&str>,
    from_lighttrack: bool,
    out: &str,
) -> Result<()> {
    let (text, reference, kind) = match (openapi, from_lighttrack) {
        (_, true) => (
            fetch(&url(&cli.base, "/openapi.json"), cli.key.as_deref())?,
            "/openapi.json".to_string(),
            "lighttrack",
        ),
        (Some(src), false) if src.starts_with("http://") || src.starts_with("https://") => {
            (fetch(src, None)?, src.to_string(), "openapi")
        }
        (Some(path), false) => (
            std::fs::read_to_string(path).with_context(|| format!("reading {path}"))?,
            path.to_string(),
            "openapi",
        ),
        (None, false) => bail!("give `--openapi <file|url>` or `--from-lighttrack`"),
    };
    let inv = lighttrack_mcpgen::openapi::scan(&text, &reference, kind).map_err(|e| anyhow!(e))?;
    super::write_json(out, &inv)?;
    let mutating = inv.operations.iter().filter(|o| o.mutating).count();
    println!(
        "scanned {} operations ({} mutating) from {} → {out}",
        inv.operations.len(),
        mutating,
        reference
    );
    println!("next: lt mcp plan {out}");
    Ok(())
}

/// GET a document. The deployment's own key is sent only to the deployment, never to a third-party
/// URL the operator pasted.
fn fetch(u: &str, key: Option<&str>) -> Result<String> {
    let mut req = client().get(u);
    if let Some(k) = key {
        req = req.bearer_auth(k);
    }
    let resp = req.send().with_context(|| format!("fetching {u}"))?;
    let status = resp.status();
    let text = resp.text()?;
    if !status.is_success() {
        bail!("fetching {u}: HTTP {}", status.as_u16());
    }
    Ok(text)
}
