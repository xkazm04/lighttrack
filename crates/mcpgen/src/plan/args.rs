//! A planned tool's `inputSchema`, `outputSchema` and the bindings from tool arguments back to the
//! upstream request.

use serde_json::{json, Map, Value};

use super::naming::arg_name;
use super::ArgBinding;
use crate::inventory::{Operation, Paging};

/// Upstream parameter names that mean "page size".
const LIMIT_PARAMS: &[&str] = &["limit", "page_size", "pageSize", "per_page", "max_results"];
/// The default page size a generated tool asks for (`MF-PAGE-01`: at most 50).
pub(crate) const DEFAULT_LIMIT: u64 = 20;
const MAX_DEFAULT_LIMIT: u64 = 50;

/// The input schema and bindings for `op`. Header and cookie parameters are not tool arguments:
/// those are where credentials travel, and a generated server sets them from its environment.
pub(crate) fn input(op: &Operation, response_format: bool) -> (Value, Vec<ArgBinding>) {
    let mut props = Map::new();
    let mut required = Vec::new();
    let mut bindings = Vec::new();
    let paging_param = match &op.paging {
        Paging::Cursor { param, .. } | Paging::Offset { param } | Paging::Page { param } => {
            Some(param.as_str())
        }
        Paging::None => None,
    };
    for p in &op.params {
        if !matches!(p.location.as_str(), "path" | "query") || Some(p.name.as_str()) == paging_param
        {
            continue;
        }
        let is_limit = p.location == "query" && LIMIT_PARAMS.contains(&p.name.as_str());
        let arg = if is_limit {
            "limit".to_string()
        } else {
            arg_name(&p.name, &op.path)
        };
        let mut schema = described(p.schema.clone(), p.description.as_deref(), || {
            format!("The `{}` {} parameter.", p.name, p.location)
        });
        if is_limit {
            let upstream = schema.get("default").and_then(Value::as_u64);
            let d = upstream.unwrap_or(DEFAULT_LIMIT).min(MAX_DEFAULT_LIMIT);
            schema["default"] = json!(d);
        }
        if p.required {
            required.push(json!(arg));
        }
        bindings.push(ArgBinding {
            arg: arg.clone(),
            location: p.location.clone(),
            name: p.name.clone(),
        });
        props.insert(arg, schema);
    }
    if !op.paging.is_none() {
        props.insert(
            "cursor".into(),
            json!({ "type": "string",
                    "description": "Opaque cursor from a previous call's `nextCursor`; omit for the first page." }),
        );
    }
    body_args(op, &mut props, &mut required, &mut bindings);
    if response_format {
        props.insert(
            "response_format".into(),
            json!({ "type": "string", "enum": ["concise", "detailed"], "default": "concise",
                    "description": "`concise` returns the fields most tasks need; `detailed` returns everything the API sent." }),
        );
    }
    let mut schema =
        json!({ "type": "object", "properties": props, "additionalProperties": false });
    if !required.is_empty() {
        schema["required"] = Value::Array(required);
    }
    (schema, bindings)
}

/// Flatten an object body into top-level arguments (the shape models fill most reliably); any other
/// body becomes one `body` argument.
fn body_args(
    op: &Operation,
    props: &mut Map<String, Value>,
    required: &mut Vec<Value>,
    bindings: &mut Vec<ArgBinding>,
) {
    let Some(body) = &op.body else { return };
    let fields = body.get("properties").and_then(Value::as_object);
    let Some(fields) = fields.filter(|f| !f.is_empty()) else {
        props.insert(
            "body".into(),
            described(body.clone(), None, || "The request body.".into()),
        );
        if op.body_required {
            required.push(json!("body"));
        }
        bindings.push(ArgBinding {
            arg: "body".into(),
            location: "body".into(),
            name: String::new(),
        });
        return;
    };
    let body_required: Vec<&str> = body
        .get("required")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    for (name, schema) in fields {
        let mut arg = super::naming::snake(name);
        if props.contains_key(&arg) {
            arg = format!("body_{arg}");
        }
        props.insert(
            arg.clone(),
            described(schema.clone(), None, || {
                format!("The `{name}` field of the request body.")
            }),
        );
        if op.body_required && body_required.contains(&name.as_str()) {
            required.push(json!(arg));
        }
        bindings.push(ArgBinding {
            arg,
            location: "body".into(),
            name: name.clone(),
        });
    }
}

/// The output schema: MCP's `structuredContent` is an object, so an array response is wrapped as
/// `{items}` (with `nextCursor` when the operation pages) and an empty one becomes `{ok}`.
pub(crate) fn output(op: &Operation) -> Value {
    let paged = !op.paging.is_none();
    let mut schema = match &op.response {
        Some(r)
            if r.get("type").and_then(Value::as_str) == Some("array")
                || r.get("items").is_some() =>
        {
            json!({ "type": "object", "properties": { "items": r }, "required": ["items"] })
        }
        Some(r) if r.get("properties").is_some() => r.clone(),
        Some(r) => {
            json!({ "type": "object", "properties": { "result": r }, "required": ["result"] })
        }
        None => {
            json!({ "type": "object", "properties": { "ok": { "type": "boolean" } }, "required": ["ok"] })
        }
    };
    if !schema.get("type").is_some_and(|t| t == "object") {
        schema["type"] = json!("object");
    }
    if paged {
        if let Some(p) = schema.get_mut("properties").and_then(Value::as_object_mut) {
            p.entry("nextCursor").or_insert(json!({
                "type": "string",
                "description": "Pass as `cursor` to get the next page; absent on the last page."
            }));
        }
    }
    schema
}

/// `schema` with a `description`, from the upstream text or the fallback.
fn described(mut schema: Value, doc: Option<&str>, fallback: impl Fn() -> String) -> Value {
    if !schema.is_object() {
        schema = json!({});
    }
    let has = schema
        .get("description")
        .and_then(Value::as_str)
        .is_some_and(|d| !d.trim().is_empty());
    if !has {
        schema["description"] = json!(doc.map(str::to_string).unwrap_or_else(fallback));
    }
    schema
}
