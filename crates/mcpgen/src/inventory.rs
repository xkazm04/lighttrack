//! `mcp/inventory.json` (`lighttrack-mcp-inventory/1`): every operation an API offers, one row
//! each, before anyone decides which become tools.
//!
//! Written by `lt mcp scan --openapi` for an OpenAPI document, or by the agent reading routes and
//! SDKs when there is none; `lt mcp lint` validates both the same way. Deterministic by design: the
//! scan stamps the source's digest, not the clock, so re-scanning an unchanged document produces a
//! byte-identical file.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The `schema` value every inventory carries.
pub const INVENTORY_SCHEMA: &str = "lighttrack-mcp-inventory/1";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Inventory {
    pub schema: String,
    pub source: Source,
    pub service: Service,
    pub operations: Vec<Operation>,
}

/// Where the inventory came from. `digest` is sha256 over the source text: the identity a plan
/// records, so a plan built from a different document is visible as such.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Source {
    /// `openapi`, `lighttrack` (the deployment's own document) or `agent` (written by hand).
    pub kind: String,
    #[serde(rename = "ref")]
    pub reference: String,
    pub digest: String,
    /// Optional, and never written by the scan itself (see the module doc).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scanned_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Service {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub auth: Vec<AuthScheme>,
}

/// One security scheme. Credentials are never values here: a generated server reads them from the
/// environment variable [`env`](Self::env) names.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthScheme {
    pub id: String,
    /// `api_key`, `http`, `oauth2`, `open_id_connect`.
    pub kind: String,
    /// `bearer` / `basic` for an `http` scheme.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scheme: Option<String>,
    /// `header` / `query` / `cookie` for an `api_key` scheme.
    #[serde(default, rename = "in", skip_serializing_if = "Option::is_none")]
    pub location: Option<String>,
    /// The header / query / cookie name an `api_key` travels in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The environment variable a generated server reads the credential from.
    pub env: String,
}

/// How a list operation pages.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "style", rename_all = "snake_case")]
pub enum Paging {
    #[default]
    None,
    /// An opaque cursor in `param`; the next one comes back in `next` (a body field or header).
    Cursor {
        param: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        next: Option<String>,
    },
    /// A numeric offset (`offset` / `skip`).
    Offset { param: String },
    /// A page number.
    Page { param: String },
}

impl Paging {
    pub fn is_none(&self) -> bool {
        matches!(self, Paging::None)
    }
}

/// One parameter of one operation, `$ref`s already resolved.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OpParam {
    pub name: String,
    /// `path`, `query`, `header` or `cookie`.
    #[serde(rename = "in")]
    pub location: String,
    #[serde(default)]
    pub required: bool,
    #[serde(default)]
    pub schema: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Operation {
    /// The `operationId`, or one derived from method and path when the document gives none.
    pub id: String,
    /// Upper-case HTTP method.
    pub method: String,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub params: Vec<OpParam>,
    /// The JSON request body's schema.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<Value>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub body_required: bool,
    /// The first 2xx JSON response's schema.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub response: Option<Value>,
    /// The security scheme ids this operation requires (effective: the document default applied).
    /// Empty means the operation is reachable without credentials.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub auth: Vec<String>,
    #[serde(default, skip_serializing_if = "Paging::is_none")]
    pub paging: Paging,
    /// Changes server state (anything but GET / HEAD / OPTIONS).
    pub mutating: bool,
    /// Removes or overwrites state (DELETE, or declared so).
    pub destructive: bool,
    /// Repeating the call has no further effect (GET, PUT, DELETE by HTTP semantics).
    pub idempotent: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub deprecated: bool,
    /// JSON Pointer to the operation in the source document, e.g. `#/paths/~1pets/get`.
    pub source_ref: String,
}

impl Inventory {
    pub fn operation(&self, id: &str) -> Option<&Operation> {
        self.operations.iter().find(|o| o.id == id)
    }
}
