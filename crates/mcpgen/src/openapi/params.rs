//! An operation's parameters, JSON request body and 2xx JSON response, `$ref`s resolved.

use serde_json::{Map, Value};

use super::refs::resolve;
use crate::inventory::OpParam;

/// Path-level parameters merged with the operation's own; the operation wins on `(name, in)`.
pub(crate) fn params(doc: &Value, path_item: &Value, op: &Value) -> Result<Vec<OpParam>, String> {
    let mut out: Vec<OpParam> = Vec::new();
    for src in [path_item.get("parameters"), op.get("parameters")]
        .into_iter()
        .flatten()
    {
        for raw in src.as_array().into_iter().flatten() {
            let p = resolve(doc, raw)?;
            let name = p
                .get("name")
                .and_then(Value::as_str)
                .ok_or("a parameter has no `name`")?
                .to_string();
            let location = p
                .get("in")
                .and_then(Value::as_str)
                .ok_or_else(|| format!("parameter `{name}` has no `in`"))?
                .to_string();
            let param = OpParam {
                required: location == "path"
                    || p.get("required").and_then(Value::as_bool).unwrap_or(false),
                schema: p
                    .get("schema")
                    .cloned()
                    .unwrap_or(Value::Object(Map::new())),
                description: text(&p, "description"),
                name,
                location,
            };
            out.retain(|q| !(q.name == param.name && q.location == param.location));
            out.push(param);
        }
    }
    Ok(out)
}

/// The JSON request body's schema and whether the body is required.
pub(crate) fn body(doc: &Value, op: &Value) -> Result<(Option<Value>, bool), String> {
    let Some(raw) = op.get("requestBody") else {
        return Ok((None, false));
    };
    let rb = resolve(doc, raw)?;
    let required = rb.get("required").and_then(Value::as_bool).unwrap_or(false);
    Ok((json_schema(rb.get("content")), required))
}

/// The first 2xx response with a JSON body, in status order (`200` before `201` before `2XX`).
pub(crate) fn response(doc: &Value, op: &Value) -> Result<Option<Value>, String> {
    let Some(responses) = op.get("responses").and_then(Value::as_object) else {
        return Ok(None);
    };
    let mut codes: Vec<&String> = responses.keys().filter(|c| c.starts_with('2')).collect();
    codes.sort();
    for code in codes {
        let r = resolve(doc, &responses[code])?;
        if let Some(s) = json_schema(r.get("content")) {
            return Ok(Some(s));
        }
    }
    Ok(None)
}

/// The schema of a `content` map's JSON media type (`application/json`, or any `+json`).
fn json_schema(content: Option<&Value>) -> Option<Value> {
    let content = content?.as_object()?;
    let mut types: Vec<&String> = content
        .keys()
        .filter(|t| t.starts_with("application/json") || t.contains("+json"))
        .collect();
    types.sort();
    types
        .first()
        .and_then(|t| content[*t].get("schema"))
        .cloned()
}

pub(crate) fn text(v: &Value, k: &str) -> Option<String> {
    v.get(k)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn operation_params_override_path_params_and_path_params_are_required() {
        let doc = json!({});
        let item = json!({ "parameters": [
            { "name": "petId", "in": "path", "schema": { "type": "string" } },
            { "name": "verbose", "in": "query", "description": "old" }
        ]});
        let op =
            json!({ "parameters": [{ "name": "verbose", "in": "query", "description": "new" }] });
        let ps = params(&doc, &item, &op).unwrap();
        assert_eq!(ps.len(), 2);
        assert!(ps[0].required, "a path parameter is always required");
        assert_eq!(ps[1].description.as_deref(), Some("new"));
    }

    #[test]
    fn the_first_json_2xx_response_wins() {
        let op = json!({ "responses": {
            "404": { "content": { "application/json": { "schema": { "type": "string" } } } },
            "201": { "content": { "application/json": { "schema": { "type": "integer" } } } },
            "200": { "content": { "text/plain": { "schema": { "type": "string" } } } }
        }});
        assert_eq!(
            response(&json!({}), &op).unwrap(),
            Some(json!({ "type": "integer" }))
        );
    }
}
