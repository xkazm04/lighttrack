//! `lt mcp …`: the MCP builder's verbs. Scan, plan and lint work on local files and never call
//! the API, except `scan --from-lighttrack`, which reads this deployment's own `/openapi.json`.

use clap::Subcommand;

#[derive(Subcommand)]
pub(crate) enum McpCmd {
    /// Inventory an API's operations from an OpenAPI 3.0/3.1 document (JSON or YAML, file or URL).
    Scan {
        /// The OpenAPI document: a path, or an http(s) URL.
        #[arg(long, conflicts_with = "from_lighttrack")]
        openapi: Option<String>,
        /// Scan this LightTrack deployment's own `/openapi.json` (at `--base`).
        #[arg(long)]
        from_lighttrack: bool,
        #[arg(long, default_value = "mcp/inventory.json")]
        out: String,
    },
    /// Propose tools, resource templates and prompts from an inventory, with exclusions and findings.
    Plan {
        /// The inventory file `lt mcp scan` wrote.
        inventory: String,
        #[arg(long, default_value = "mcp/plan.json")]
        out: String,
    },
    /// Check an inventory, plan or tool catalog against the MF-* rules; exits 1 on any error.
    Lint {
        /// The file to check (its `schema` field says which kind it is).
        #[arg(required_unless_present = "catalog")]
        file: Option<String>,
        /// A raw `tools/list` answer (e.g. from the MCP Inspector) to convert into a catalog.
        #[arg(long, requires = "write")]
        catalog: Option<String>,
        /// Where to write the converted catalog (`lighttrack-tool-catalog/1`).
        #[arg(long)]
        write: Option<String>,
        /// The server name to record in a converted catalog.
        #[arg(long)]
        server: Option<String>,
    },
}
