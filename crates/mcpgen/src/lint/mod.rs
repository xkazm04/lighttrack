//! `lt mcp lint`: the `MF-*` rules over an inventory, a plan or a tool catalog (detected by its
//! `schema` field). Any `error` finding makes the verb exit 1.
//!
//! Rules work on a [`ToolView`], one shape for a planned tool and a catalogued one, so a rule is
//! written once. What only a plan knows (the HTTP method behind a tool, the transport) is optional
//! on the view, and the rules that need it run only when it is there.

mod annot;
mod desc;
pub mod eval_leak;
mod name;
mod schema;
pub mod sec;

use serde_json::Value;

use lighttrack_core::{ToolAnnotations, ToolCatalog, TOOL_CATALOG_SCHEMA};

use crate::finding::{sort, Finding};
use crate::inventory::{Inventory, Paging, INVENTORY_SCHEMA};
use crate::plan::{Plan, PLAN_SCHEMA};

pub use desc::{confusable_pairs, CONFUSABLE_JACCARD};
pub use eval_leak::eval_leak;

/// One tool, as every rule sees it.
pub(crate) struct ToolView<'a> {
    pub(crate) name: &'a str,
    pub(crate) description: &'a str,
    pub(crate) input_schema: &'a Value,
    pub(crate) output_schema: Option<&'a Value>,
    pub(crate) annotations: &'a ToolAnnotations,
    /// The upstream HTTP method (plans only).
    pub(crate) method: Option<&'a str>,
    /// Upstream paging (plans only); a catalog's list tools are recognised by shape instead.
    pub(crate) paging: Option<&'a Paging>,
}

/// What kind of file was linted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileKind {
    Inventory,
    Plan,
    Catalog,
}

impl FileKind {
    pub fn as_str(self) -> &'static str {
        match self {
            FileKind::Inventory => "inventory",
            FileKind::Plan => "plan",
            FileKind::Catalog => "catalog",
        }
    }
}

/// Lint any of the three files, by its `schema` field.
pub fn lint_value(v: &Value) -> Result<(FileKind, Vec<Finding>), String> {
    let schema = v.get("schema").and_then(Value::as_str).unwrap_or("");
    let parse_err = |what: &str, e: serde_json::Error| format!("not a valid {what}: {e}");
    match schema {
        INVENTORY_SCHEMA => {
            let inv: Inventory =
                serde_json::from_value(v.clone()).map_err(|e| parse_err("inventory", e))?;
            Ok((FileKind::Inventory, lint_inventory(&inv)))
        }
        PLAN_SCHEMA => {
            let plan: Plan = serde_json::from_value(v.clone()).map_err(|e| parse_err("plan", e))?;
            Ok((FileKind::Plan, lint_plan(&plan, None)))
        }
        TOOL_CATALOG_SCHEMA => {
            let cat = ToolCatalog::parse(v)?;
            Ok((FileKind::Catalog, lint_catalog(&cat)))
        }
        other => Err(format!(
            "unknown `schema` `{other}`: lint reads {INVENTORY_SCHEMA}, {PLAN_SCHEMA} or \
             {TOOL_CATALOG_SCHEMA}"
        )),
    }
}

/// Inventory rules: annotation consistency with HTTP semantics, and credential operations flagged
/// early (as `info`; the plan is where they are excluded).
pub fn lint_inventory(inv: &Inventory) -> Vec<Finding> {
    let mut out = Vec::new();
    for op in &inv.operations {
        out.extend(annot::inventory_op(op));
        if let Some(why) = sec::secret_operation(op) {
            out.push(Finding::new(
                "MF-SEC-01",
                crate::finding::Severity::Info,
                &op.id,
                format!("{why}; `lt mcp plan` excludes it"),
            ));
        }
    }
    sort(&mut out);
    out
}

/// Plan rules: every tool rule, plus what only a plan can say (method consistency, transport and
/// auth). `inv`, when given, is the inventory the plan's operations are checked against.
pub fn lint_plan(plan: &Plan, inv: Option<&Inventory>) -> Vec<Finding> {
    let views: Vec<ToolView> = plan
        .tools
        .iter()
        .map(|t| ToolView {
            name: &t.name,
            description: &t.description,
            input_schema: &t.input_schema,
            output_schema: t.output_schema.as_ref(),
            annotations: &t.annotations,
            method: Some(&t.method),
            paging: Some(&t.paging),
        })
        .collect();
    let mut out = tool_rules(&views);
    out.extend(name::duplicates(plan.tools.iter().map(|t| t.name.as_str())));
    out.extend(sec::plan_tools(plan, inv));
    out.extend(sec::transport(plan));
    sort(&mut out);
    out
}

/// Catalog rules: everything a `tools/list` answer alone can show.
pub fn lint_catalog(cat: &ToolCatalog) -> Vec<Finding> {
    let views: Vec<ToolView> = cat
        .tools
        .iter()
        .map(|t| ToolView {
            name: &t.name,
            description: &t.description,
            input_schema: &t.input_schema,
            output_schema: t.output_schema.as_ref(),
            annotations: &t.annotations,
            method: None,
            paging: None,
        })
        .collect();
    let mut out = tool_rules(&views);
    out.extend(sec::catalog_tools(&views));
    sort(&mut out);
    out
}

fn tool_rules(views: &[ToolView]) -> Vec<Finding> {
    let mut out = Vec::new();
    out.extend(name::names(views));
    out.extend(desc::descriptions(views));
    for v in views {
        out.extend(schema::input(v));
        out.extend(schema::paging(v));
        out.extend(schema::output(v));
        out.extend(annot::tool(v));
        out.extend(sec::secret_args(v));
    }
    out
}

/// Errors in `findings`.
pub fn error_count(findings: &[Finding]) -> usize {
    findings.iter().filter(|f| f.is_error()).count()
}
