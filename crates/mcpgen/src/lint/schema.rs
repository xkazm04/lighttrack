//! `MF-SCHEMA-01` (input schemas a model can fill), `MF-PAGE-01` (cursor paging, small pages) and
//! `MF-OUT-01` (structured results declare an output schema).

use serde_json::Value;

use super::ToolView;
use crate::finding::{Finding, Severity};

const MAX_DEFAULT_LIMIT: u64 = 50;

pub(super) fn input(v: &ToolView) -> Vec<Finding> {
    let mut out = Vec::new();
    let s = v.input_schema;
    let warn = |msg: String| Finding::new("MF-SCHEMA-01", Severity::Warn, v.name, msg);
    if s.get("type").and_then(Value::as_str) != Some("object") {
        out.push(warn("`inputSchema.type` must be `object`".into()));
        return out;
    }
    let props = s.get("properties").and_then(Value::as_object);
    match props {
        Some(p) if !p.is_empty() => {
            for (name, schema) in p {
                let described = schema
                    .get("description")
                    .and_then(Value::as_str)
                    .is_some_and(|d| !d.trim().is_empty());
                if !described {
                    out.push(warn(format!("argument `{name}` has no description")));
                }
                if name == "id" {
                    out.push(warn(
                        "argument `id` is ambiguous across tools; name what it identifies \
                         (`user_id`, `order_id`)"
                            .into(),
                    ));
                }
            }
        }
        _ => {
            if s.get("additionalProperties") != Some(&Value::Bool(false)) {
                out.push(warn(
                    "the tool takes no arguments; say so with `additionalProperties: false`".into(),
                ));
            }
        }
    }
    out
}

/// A list tool: a plan says so through its paging; a catalog tool is one whose output carries an
/// `items` array, or that takes a `cursor`.
fn is_list(v: &ToolView) -> bool {
    if let Some(p) = v.paging {
        return !p.is_none();
    }
    let out_items = v
        .output_schema
        .and_then(|o| o.pointer("/properties/items/type"))
        .and_then(Value::as_str)
        == Some("array");
    out_items || prop(v.input_schema, "cursor").is_some()
}

pub(super) fn paging(v: &ToolView) -> Vec<Finding> {
    if !is_list(v) {
        return Vec::new();
    }
    let mut out = Vec::new();
    let warn = |msg: String| Finding::new("MF-PAGE-01", Severity::Warn, v.name, msg);
    if prop(v.input_schema, "cursor").is_none() {
        out.push(warn(
            "a list tool should take an opaque `cursor` argument (MCP pagination)".into(),
        ));
    }
    let returns_next = v
        .output_schema
        .and_then(|o| o.pointer("/properties/nextCursor"))
        .is_some();
    if !returns_next {
        out.push(warn(
            "a list tool should return `nextCursor` in its structured result".into(),
        ));
    }
    if let Some(d) = prop(v.input_schema, "limit")
        .and_then(|l| l.get("default"))
        .and_then(Value::as_u64)
    {
        if d > MAX_DEFAULT_LIMIT {
            out.push(warn(format!(
                "default `limit` is {d}; keep it at {MAX_DEFAULT_LIMIT} or below so one call \
                 cannot flood the context window"
            )));
        }
    }
    out
}

pub(super) fn output(v: &ToolView) -> Vec<Finding> {
    match v.output_schema {
        None => vec![Finding::new(
            "MF-OUT-01",
            Severity::Warn,
            v.name,
            "no `outputSchema`: declare one and return `structuredContent` (with the same JSON as \
             text) so clients can use the result without parsing prose",
        )],
        Some(o) if o.get("type").and_then(Value::as_str) != Some("object") => {
            vec![Finding::new(
                "MF-OUT-01",
                Severity::Warn,
                v.name,
                "`outputSchema.type` must be `object` (structuredContent is an object)",
            )]
        }
        _ => Vec::new(),
    }
}

fn prop<'a>(schema: &'a Value, name: &str) -> Option<&'a Value> {
    schema.get("properties")?.get(name)
}
