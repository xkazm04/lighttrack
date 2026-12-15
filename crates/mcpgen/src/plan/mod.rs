//! `mcp/plan.json` (`lighttrack-mcp-plan/1`): which operations become tools, resources and
//! prompts, under which names and descriptions, and which are left out and why.
//!
//! The plan is the reviewable middle step between a scan and a server. `lt mcp plan` proposes one
//! from an inventory with its heuristics; the agent then curates it (consolidates,
//! renames, writes real descriptions) and `lt mcp lint` holds the result to the `MF-*` rules.

mod args;
pub mod heuristics;
pub mod naming;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use lighttrack_core::{ToolAnnotations, ToolCatalog, ToolDef, ToolServer, TOOL_CATALOG_SCHEMA};

use crate::finding::Finding;
use crate::inventory::{AuthScheme, Paging};

/// The `schema` value every plan carries.
pub const PLAN_SCHEMA: &str = "lighttrack-mcp-plan/1";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Plan {
    pub schema: String,
    /// The inventory's `source.digest` this plan was built from.
    pub inventory_digest: String,
    pub server: PlanServer,
    pub tools: Vec<PlannedTool>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub resources: Vec<PlannedResource>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub prompts: Vec<PlannedPrompt>,
    /// Named multi-step tasks (e.g. "find a pet, then order it"). `evals init` writes `multi` case
    /// slots for each.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub workflows: Vec<Workflow>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub excluded: Vec<Exclusion>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub findings: Vec<Finding>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlanServer {
    /// Package / service name, e.g. `petstore-mcp`.
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub version: String,
    /// The shared tool-name prefix, e.g. `petstore` (`MF-NAME-02`).
    pub prefix: String,
    /// How clients reach the server: `stdio`, or `streamable_http` (both templates render both
    /// entry points; this is what the plan declares, and what `MF-SEC-02` reads).
    pub transport: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    /// Credentials the server uses *upstream*, toward its API. They never authenticate callers.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub auth: Vec<AuthScheme>,
    /// Serve as an OAuth 2.1 resource server over HTTP (M9, D64). Absent: no inbound
    /// authentication, which `MF-SEC-02` refuses for a mutating tool off stdio.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oauth: Option<PlanOAuth>,
}

/// Inbound authentication for the HTTP entry: which scopes every request's token must carry.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanOAuth {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scopes: Vec<String>,
}

/// Where one tool argument goes on the upstream request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArgBinding {
    /// The tool argument name.
    pub arg: String,
    /// `path`, `query`, `header` or `body` (a body field).
    #[serde(rename = "in")]
    pub location: String,
    /// The upstream parameter or body field name.
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlannedTool {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub description: String,
    /// The inventory operation this tool calls.
    pub operation: String,
    pub method: String,
    pub path: String,
    pub input_schema: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_schema: Option<Value>,
    pub annotations: ToolAnnotations,
    #[serde(default, skip_serializing_if = "Paging::is_none")]
    pub paging: Paging,
    /// Offer a `response_format: concise|detailed` argument.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub response_format: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bindings: Vec<ArgBinding>,
    /// Security scheme ids the upstream call needs.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub auth: Vec<String>,
}

impl PlannedTool {
    pub fn to_tool_def(&self) -> ToolDef {
        ToolDef {
            name: self.name.clone(),
            title: self.title.clone(),
            description: self.description.clone(),
            input_schema: self.input_schema.clone(),
            output_schema: self.output_schema.clone(),
            annotations: self.annotations.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlannedResource {
    /// RFC 6570 template, e.g. `petstore://pets/{petId}`.
    pub uri_template: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub description: String,
    pub operation: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PromptArg {
    pub name: String,
    pub description: String,
    #[serde(default)]
    pub required: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlannedPrompt {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub description: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub arguments: Vec<PromptArg>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Workflow {
    pub name: String,
    pub description: String,
    /// Tool names, in the order the task calls them.
    pub tools: Vec<String>,
}

/// An operation deliberately not exposed, with the rule that excluded it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Exclusion {
    pub operation: String,
    pub rule: String,
    pub reason: String,
}

impl Plan {
    /// The catalog this plan's server will answer `tools/list` with, in listing order. `evals
    /// init` can start from it before the server exists; `npm run catalog` replaces it with the
    /// server's real answer.
    pub fn to_catalog(&self) -> ToolCatalog {
        ToolCatalog {
            schema: TOOL_CATALOG_SCHEMA.to_string(),
            server: ToolServer {
                name: self.server.name.clone(),
                version: Some(self.server.version.clone()),
            },
            protocol_version: Some(crate::versions::spec_revision().to_string()),
            captured_at: None,
            tools: self.tools.iter().map(PlannedTool::to_tool_def).collect(),
        }
    }
}
