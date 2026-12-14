//! Local `$ref` resolution (`#/components/...`). Remote refs are refused by name: a scan that
//! fetched other documents would no longer be a function of the one file it was given.

use serde_json::{json, Map, Value};

/// Deepest chain of refs followed before a schema is cut off. Real documents nest a handful deep;
/// this only stops a pathological one.
const MAX_DEPTH: usize = 32;

/// `v` with every local `$ref` inlined. A ref that points back into its own chain (a recursive
/// schema, e.g. a tree node) is replaced by a described object instead of recursing forever.
pub(crate) fn resolve(doc: &Value, v: &Value) -> Result<Value, String> {
    let mut stack = Vec::new();
    walk(doc, v, &mut stack)
}

fn walk(doc: &Value, v: &Value, stack: &mut Vec<String>) -> Result<Value, String> {
    match v {
        Value::Object(m) => {
            if let Some(r) = m.get("$ref").and_then(Value::as_str) {
                return follow(doc, r, m, stack);
            }
            let mut out = Map::new();
            for (k, child) in m {
                out.insert(k.clone(), walk(doc, child, stack)?);
            }
            Ok(Value::Object(out))
        }
        Value::Array(a) => Ok(Value::Array(
            a.iter()
                .map(|c| walk(doc, c, stack))
                .collect::<Result<_, _>>()?,
        )),
        other => Ok(other.clone()),
    }
}

fn follow(
    doc: &Value,
    r: &str,
    holder: &Map<String, Value>,
    stack: &mut Vec<String>,
) -> Result<Value, String> {
    let Some(pointer) = r.strip_prefix('#') else {
        return Err(format!(
            "`$ref: {r}` points outside this document; only local refs (`#/…`) are resolved"
        ));
    };
    if stack.iter().any(|s| s == r) || stack.len() >= MAX_DEPTH {
        let name = r.rsplit('/').next().unwrap_or(r);
        return Ok(json!({
            "type": "object",
            "description": format!("(recursive reference to {name}, not expanded)"),
        }));
    }
    let target = doc
        .pointer(pointer)
        .ok_or_else(|| format!("`$ref: {r}` does not resolve in this document"))?;
    stack.push(r.to_string());
    let mut resolved = walk(doc, target, stack)?;
    stack.pop();
    // OpenAPI 3.1 allows siblings beside `$ref` (a description that refines the target's).
    if let Value::Object(out) = &mut resolved {
        for (k, v) in holder {
            if k != "$ref" {
                out.insert(k.clone(), walk(doc, v, stack)?);
            }
        }
    }
    Ok(resolved)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_refs_inline_and_a_cycle_is_cut() {
        let doc = json!({ "components": { "schemas": {
            "Pet": { "type": "object", "properties": { "tag": { "$ref": "#/components/schemas/Tag" } } },
            "Tag": { "type": "string" },
            "Node": { "type": "object", "properties": { "child": { "$ref": "#/components/schemas/Node" } } }
        }}});
        let pet = resolve(&doc, &json!({ "$ref": "#/components/schemas/Pet" })).unwrap();
        assert_eq!(pet["properties"]["tag"]["type"], "string");
        let node = resolve(&doc, &json!({ "$ref": "#/components/schemas/Node" })).unwrap();
        let child = &node["properties"]["child"];
        assert!(child["description"].as_str().unwrap().contains("recursive"));
        assert!(resolve(&doc, &json!({ "$ref": "other.yaml#/x" })).is_err());
        assert!(resolve(&doc, &json!({ "$ref": "#/nope" })).is_err());
    }
}
