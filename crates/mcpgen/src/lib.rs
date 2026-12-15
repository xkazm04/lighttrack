//! `lighttrack-mcpgen`: the deterministic half of the MCP builder.
//!
//! The `lighttrack-mcp-builder` skill holds the judgment (which operations deserve a tool, what a
//! good description says, when to stop tuning); this crate holds everything that must come out the
//! same twice: the OpenAPI scan, the plan heuristics, the `MF-*` lint rules, the pinned templates
//! and the eval skeleton. The `lt mcp …` verbs in `lighttrack-cli` are thin wrappers over it.
//! See `docs/MCP_BUILDER.md`.

pub mod catalog;
pub mod evals;
pub mod finding;
pub mod inventory;
pub mod lint;
pub mod openapi;
pub mod plan;
pub mod render;
pub mod versions;

pub use finding::{Finding, Severity};
// The catalog types live in core (a benchmark target carries them); re-exported so a caller of this
// crate needs no second dependency to name them.
pub use inventory::{
    AuthScheme, Inventory, OpParam, Operation, Paging, Service, Source, INVENTORY_SCHEMA,
};
pub use lighttrack_core::{ToolAnnotations, ToolCatalog, ToolDef, ToolServer, TOOL_CATALOG_SCHEMA};
pub use plan::{
    ArgBinding, Exclusion, Plan, PlanOAuth, PlanServer, PlannedPrompt, PlannedResource,
    PlannedTool, PromptArg, Workflow, PLAN_SCHEMA,
};
