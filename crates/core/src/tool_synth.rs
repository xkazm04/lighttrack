//! The known-good answer a tool-use case's constraints imply, built without a model.
//!
//! `lt-runner spec check` mutates this answer and `lt mcp evals check` validates it against the
//! tool's input schema, so both read one synthesis. A value comes from the operator when the
//! operator names one (`eq`, the first of `in`, the `contains` needle, a `range` end), else from
//! the constraint's `example`, else — for `present` and `any`, which name no value — from the
//! argument's declared JSON type. A `regex` names no value and no type default can be trusted to
//! match it, so it needs an `example`; without one the case is reported as unsynthesizable.

use serde_json::{json, Value};

use crate::tool_catalog::ToolCatalog;
use crate::tool_expect::{ArgConstraint, ArgOp, CandidateCall, CandidateCalls, ExpectedCalls};

/// The value a known-good call sends for one listed argument. `schema_type` is the argument's
/// declared JSON type, used only by `present` and `any`.
pub fn known_good_value(con: &ArgConstraint, schema_type: Option<&str>) -> Result<Value, String> {
    if let Some(ex) = &con.example {
        return Ok(ex.clone());
    }
    match con.op()? {
        ArgOp::Eq(v) => Ok(v.clone()),
        ArgOp::In(set) => set
            .first()
            .cloned()
            .ok_or_else(|| "`in` lists no values".to_string()),
        ArgOp::Contains(needle) => Ok(json!(needle)),
        ArgOp::Range(r) => Ok(json!(r.min.or(r.max).unwrap_or(0.0))),
        ArgOp::Regex(p) => Err(format!(
            "`regex: {p}` names no value; give the constraint an `example` that matches it"
        )),
        ArgOp::Present | ArgOp::Any => Ok(type_default(schema_type)),
    }
}

/// A plausible value of a JSON-Schema `type`, for arguments the case does not pin.
pub fn type_default(schema_type: Option<&str>) -> Value {
    match schema_type {
        Some("integer") => json!(1),
        Some("number") => json!(1.5),
        Some("boolean") => json!(true),
        Some("array") => json!([]),
        Some("object") => json!({}),
        _ => json!("example"),
    }
}

/// The declared JSON type of `tool.arg` in `catalog`, when there is one.
pub fn arg_type<'a>(catalog: Option<&'a ToolCatalog>, tool: &str, arg: &str) -> Option<&'a str> {
    catalog?
        .tool(tool)?
        .input_schema
        .get("properties")?
        .get(arg)?
        .get("type")?
        .as_str()
}

/// The candidate a correct answer to `exp` would be: every expected call, in order, with every
/// listed argument set to its known-good value. A negative case's known-good answer calls nothing.
pub fn known_good(
    exp: &ExpectedCalls,
    catalog: Option<&ToolCatalog>,
) -> Result<CandidateCalls, String> {
    let mut calls = Vec::with_capacity(exp.calls.len());
    for c in &exp.calls {
        let mut args = serde_json::Map::new();
        for (arg, con) in &c.args {
            let v = known_good_value(con, arg_type(catalog, &c.name, arg))
                .map_err(|why| format!("`{}.{arg}`: {why}", c.name))?;
            args.insert(arg.clone(), v);
        }
        calls.push(CandidateCall {
            name: c.name.clone(),
            arguments: Value::Object(args),
        });
    }
    Ok(CandidateCalls {
        tool_calls: calls,
        content: exp
            .calls
            .is_empty()
            .then(|| "No tool applies to this request.".to_string()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn exp(v: Value) -> ExpectedCalls {
        ExpectedCalls::parse(&v.to_string()).unwrap()
    }

    #[test]
    fn each_operator_names_its_value_and_a_regex_needs_an_example() {
        let e = exp(json!({ "calls": [{ "name": "t", "args": {
            "a": { "eq": 3 }, "b": { "in": ["x", "y"] }, "c": { "contains": "cat" },
            "d": { "range": { "min": 2, "max": 9 } }, "e": { "present": true },
            "f": { "any": true }, "g": { "regex": "^o-\\d+$", "example": "o-1" },
        }}]}));
        let k = known_good(&e, None).unwrap();
        assert_eq!(
            k.tool_calls[0].arguments,
            json!({ "a": 3, "b": "x", "c": "cat", "d": 2.0, "e": "example", "f": "example",
                    "g": "o-1" })
        );
        let bare = exp(json!({ "calls": [{ "name": "t", "args": { "g": { "regex": "^x$" } } }] }));
        assert!(known_good(&bare, None).unwrap_err().contains("t.g"));
    }

    #[test]
    fn a_negative_case_calls_nothing_and_types_come_from_the_catalog() {
        let k = known_good(&exp(json!({ "calls": [] })), None).unwrap();
        assert!(k.tool_calls.is_empty() && k.content.is_some());
        let cat = ToolCatalog::parse(&json!({
            "schema": "lighttrack-tool-catalog/1", "server": { "name": "s" },
            "tools": [{ "name": "t", "description": "d", "annotations": {},
                "input_schema": { "type": "object", "properties": { "n": { "type": "integer" } } } }],
        }))
        .unwrap();
        let e = exp(json!({ "calls": [{ "name": "t", "args": { "n": { "present": true } } }] }));
        assert_eq!(
            known_good(&e, Some(&cat)).unwrap().tool_calls[0].arguments,
            json!({ "n": 1 })
        );
    }
}
