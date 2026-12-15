//! `MF-SEC-01` (no secret-minting or credential operation, no secret argument) and `MF-SEC-02` (no
//! unauthenticated writes over a network transport).
//!
//! `MF-SEC-01` mirrors LightTrack's own MCP rule (`CLAUDE.md`: don't expose secret-minting over MCP
//! — a key in a tool result is a key in a transcript). Credentials belong in the server's
//! environment, never in a tool's arguments or results.

use serde_json::Value;

use super::ToolView;
use crate::finding::{Finding, Severity};
use crate::inventory::{Inventory, Operation};
use crate::plan::Plan;

/// Path segments / name words that mark a credential resource.
const CREDENTIAL_WORDS: &[&str] = &[
    "key",
    "keys",
    "apikey",
    "apikeys",
    "token",
    "tokens",
    "secret",
    "secrets",
    "credential",
    "credentials",
    "password",
    "passwords",
];
/// Description phrases that mark an operation returning or setting a secret.
const SECRET_PHRASES: &[&str] = &[
    "secret",
    "api key",
    "password",
    "shown once",
    "returned once",
    "shown exactly once",
];
/// Argument names that are credentials.
const SECRET_ARGS: &[&str] = &[
    "password",
    "passwd",
    "secret",
    "client_secret",
    "api_key",
    "apikey",
    "access_token",
    "refresh_token",
    "authorization",
    "private_key",
    "bearer_token",
];

fn words(s: &str) -> Vec<String> {
    crate::plan::naming::snake(s)
        .split('_')
        .map(str::to_string)
        .collect()
}

/// Why `op` mints, rotates or handles a credential, or `None`. Only mutating operations: listing
/// key *metadata* is not minting one.
pub fn secret_operation(op: &Operation) -> Option<String> {
    if !op.mutating {
        return None;
    }
    let path_hit = op
        .path
        .split('/')
        .filter(|s| !s.starts_with('{'))
        .flat_map(words)
        .chain(words(&op.id))
        .find(|w| CREDENTIAL_WORDS.contains(&w.as_str()));
    if let Some(w) = path_hit {
        return Some(format!(
            "`{} {}` acts on a credential (`{w}`); a secret in a tool result is a secret in the \
             agent's transcript",
            op.method, op.path
        ));
    }
    let text = format!(
        "{} {}",
        op.summary.as_deref().unwrap_or(""),
        op.description.as_deref().unwrap_or("")
    )
    .to_lowercase();
    SECRET_PHRASES.iter().find(|p| text.contains(**p)).map(|p| {
        format!(
            "`{} {}` is described as handling a credential (\"{p}\"); keep it off the tool surface",
            op.method, op.path
        )
    })
}

/// Plan tools that point at a credential operation (an agent may have re-added one by hand).
pub(super) fn plan_tools(plan: &Plan, inv: Option<&Inventory>) -> Vec<Finding> {
    plan.tools
        .iter()
        .filter_map(|t| {
            let why = match inv.and_then(|i| i.operation(&t.operation)) {
                Some(op) => secret_operation(op),
                None => secret_operation(&Operation {
                    id: t.operation.clone(),
                    method: t.method.clone(),
                    path: t.path.clone(),
                    summary: t.title.clone(),
                    description: Some(t.description.clone()),
                    tags: Vec::new(),
                    params: Vec::new(),
                    body: None,
                    body_required: false,
                    response: None,
                    auth: Vec::new(),
                    paging: Default::default(),
                    mutating: !t.method.eq_ignore_ascii_case("GET"),
                    destructive: false,
                    idempotent: false,
                    deprecated: false,
                    source_ref: String::new(),
                }),
            }?;
            Some(Finding::new("MF-SEC-01", Severity::Error, &t.name, why))
        })
        .collect()
}

/// Catalog tools whose name says they mint or rotate a credential and that are not read-only.
pub(super) fn catalog_tools(views: &[ToolView]) -> Vec<Finding> {
    views
        .iter()
        .filter(|v| v.annotations.read_only != Some(true))
        .filter_map(|v| {
            let w = words(v.name)
                .into_iter()
                .find(|w| CREDENTIAL_WORDS.contains(&w.as_str()))?;
            Some(Finding::new(
                "MF-SEC-01",
                Severity::Error,
                v.name,
                format!(
                    "a non-read-only tool acting on a credential (`{w}`); a secret in a tool \
                     result is a secret in the agent's transcript"
                ),
            ))
        })
        .collect()
}

/// An argument that is a credential, or a secret mirrored into a header (`x-mcp-header`, SEP-2243).
pub(super) fn secret_args(v: &ToolView) -> Vec<Finding> {
    let Some(props) = v.input_schema.get("properties").and_then(Value::as_object) else {
        return Vec::new();
    };
    props
        .iter()
        .filter(|(name, _)| SECRET_ARGS.contains(&crate::plan::naming::snake(name).as_str()))
        .map(|(name, schema)| {
            let header = schema.get("x-mcp-header").is_some();
            Finding::new(
                "MF-SEC-01",
                Severity::Error,
                v.name,
                if header {
                    format!("argument `{name}` is a credential mirrored into a header; read it from the server's environment")
                } else {
                    format!("argument `{name}` is a credential; read it from the server's environment, never from the model")
                },
            )
        })
        .collect()
}

/// `MF-SEC-02`: a mutating tool served over a network transport with no inbound authentication.
/// `server.auth` does not count: it lists the credentials the server spends upstream, so a reachable
/// port in front of them is the case this rule exists for (D65).
pub(super) fn transport(plan: &Plan) -> Vec<Finding> {
    if plan.server.transport == "stdio" || plan.server.oauth.is_some() {
        return Vec::new();
    }
    plan.tools
        .iter()
        .filter(|t| t.annotations.read_only != Some(true))
        .map(|t| {
            Finding::new(
                "MF-SEC-02",
                Severity::Error,
                &t.name,
                format!(
                    "a mutating tool on the `{}` transport with no authentication; anyone who \
                     can reach the port can call it (declare `server.oauth` and serve it as an \
                     OAuth resource server; upstream credentials in `server.auth` do not count)",
                    plan.server.transport
                ),
            )
        })
        .collect()
}
