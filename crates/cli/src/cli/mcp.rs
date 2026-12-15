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
    /// Render a plan as a server project (TypeScript: stdio, zod, vitest; Python: MCPServer, pytest;
    /// both with the LightTrack connector), every dependency pinned from VERSIONS.toml. Refuses a plan with lint errors and never
    /// overwrites a file without --force.
    New {
        /// The plan (`lighttrack-mcp-plan/1`).
        #[arg(long, default_value = "mcp/plan.json")]
        plan: String,
        /// The template language: `ts` (TypeScript) or `py` (Python).
        #[arg(long, default_value = "ts")]
        lang: String,
        /// The project directory to write (created if missing).
        #[arg(long)]
        out: String,
        /// Overwrite files that already exist.
        #[arg(long)]
        force: bool,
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
    /// Tool-use eval suites: `init` lays out the case slots, `check` decides whether a suite can be
    /// trusted to gate anything.
    Evals {
        #[command(subcommand)]
        action: EvalsCmd,
    },
    /// The `lighttrack-mcp-builder` agent skill, embedded in this binary.
    Skill {
        #[command(subcommand)]
        action: SkillCmd,
    },
    /// A connected MCP server's recorded tool calls, newest first (from its OTLP spans).
    Calls {
        #[arg(long)]
        project: Option<String>,
        /// The MCP server (its OTel `service.name`).
        #[arg(long)]
        server: Option<String>,
        #[arg(long)]
        tool: Option<String>,
        /// `success` or `error`.
        #[arg(long)]
        status: Option<String>,
        /// A window start: RFC3339, or `30m`, `1h`, `7d` ago.
        #[arg(long)]
        since: Option<String>,
        #[arg(long, default_value_t = 20)]
        limit: usize,
        /// The cursor from a previous page's `X-Next-Cursor`.
        #[arg(long)]
        cursor: Option<String>,
    },
    /// Per-tool production health (calls, error rate, p50/p95, last seen); with `--benchmark`,
    /// beside each tool's pass rate in that benchmark's latest tool-use eval run.
    Report {
        #[arg(long)]
        project: Option<String>,
        #[arg(long)]
        server: Option<String>,
        /// A window start: RFC3339, or `30m`, `1h`, `7d` ago.
        #[arg(long)]
        since: Option<String>,
        /// A tool-use benchmark whose latest run to join.
        #[arg(long)]
        benchmark: Option<String>,
    },
}

#[derive(Subcommand)]
pub(crate) enum EvalsCmd {
    /// Write a suite skeleton from a tool catalog: cases.jsonl (slots per tool, per confusable pair,
    /// negatives, a seeded holdout share), lighttrack.yml and a README. Never overwrites without
    /// --force.
    Init {
        /// The tool catalog (`lighttrack-tool-catalog/1`, or a raw tools/list answer).
        #[arg(long)]
        catalog: String,
        #[arg(long, default_value = "evals/mcp")]
        out: String,
        /// Seeds the holdout draw.
        #[arg(long, default_value_t = 1)]
        seed: u64,
        /// The share of cases marked `holdout: true`.
        #[arg(long, default_value_t = 0.25)]
        holdout: f64,
        /// A plan whose `workflows` become multi-call slots.
        #[arg(long)]
        plan: Option<String>,
        #[arg(long)]
        force: bool,
        /// Also write results.yml: lane 2, the same cases run through the server's /eval harness
        /// (results checked, answers judged).
        #[arg(long)]
        results: bool,
    },
    /// Check a suite: ids, placeholders, schema validity, coverage, negatives, holdout share and
    /// MF-EVAL-LEAK. Exits 1 on any error.
    Check {
        /// The suite's spec file (lighttrack.yml).
        spec: String,
        /// The holdout share the suite must reach.
        #[arg(long, default_value_t = 0.25)]
        holdout: f64,
    },
}

#[derive(Subcommand)]
pub(crate) enum SkillCmd {
    /// Write the skill into <dir>/.claude/skills/lighttrack-mcp-builder/. Never overwrites without
    /// --force.
    Install {
        /// The repository to install into.
        #[arg(long, default_value = ".")]
        dir: String,
        #[arg(long)]
        force: bool,
    },
}
