//! The known-good answer a tool-use case's constraints imply, built without a model.
//!
//! `lt-runner spec check` mutates this answer and `lt mcp evals check` validates it against the
//! tool's input schema, so both read one synthesis. A value comes from the operator when the
//! operator names one (`eq`, the first of `in`, the `contains` needle, a `range` end), else from
//! the constraint's `example`, else — for `present` and `any`, which name no value — from the
//! argument's declared JSON type. A `regex` names no value and no type default can be trusted to
//! match it, so it needs an `example`; without one the case is reported as unsynthesizable.

use serde_json::{json, Value};

use crate::tool_candidate::{CandidateCall, CandidateCalls};
use crate::tool_catalog::{ToolCatalog, ToolEffect};
use crate::tool_expect::{ArgConstraint, ArgOp, ExpectedCalls};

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
///
/// For a lane-2 case (one that constrains results) each call also carries a result that satisfies
/// its result constraints, except a call the catalog marks destructive: the harness records that
/// as an intent and never runs it, so it has no result, and a result constraint on it is refused.
pub fn known_good(
    exp: &ExpectedCalls,
    catalog: Option<&ToolCatalog>,
) -> Result<CandidateCalls, String> {
    let lane2 = exp.constrains_results();
    let mut calls = Vec::with_capacity(exp.calls.len());
    for c in &exp.calls {
        let mut args = serde_json::Map::new();
        for (arg, con) in &c.args {
            let v = known_good_value(con, arg_type(catalog, &c.name, arg))
                .map_err(|why| format!("`{}.{arg}`: {why}", c.name))?;
            args.insert(arg.clone(), v);
        }
        let mut call = CandidateCall::new(c.name.clone(), Value::Object(args));
        let destructive = catalog
            .and_then(|cat| cat.tool(&c.name))
            .is_some_and(|t| t.annotations.effect() == ToolEffect::Destructive);
        if lane2 && destructive {
            if !c.result.is_empty() {
                return Err(format!(
                    "`{}` is destructive, so the eval harness records it as an intent and never \
                     runs it; its `result` constraints can never hold",
                    c.name
                ));
            }
            call.intent = true;
        } else if !c.result.is_empty() {
            call.result = Some(
                known_good_result(&c.result).map_err(|why| format!("`{}` result {why}", c.name))?,
            );
        }
        calls.push(call);
    }
    Ok(CandidateCalls {
        tool_calls: calls,
        content: exp
            .answer
            .clone()
            .or_else(|| exp.calls.is_empty().then(|| NEGATIVE_REPLY.to_string())),
    })
}

/// The reply a synthesised negative answer gives.
const NEGATIVE_REPLY: &str = "No tool applies to this request.";

/// A result document in which every pointer holds its constraint's known-good value.
pub fn known_good_result(
    result: &std::collections::BTreeMap<String, ArgConstraint>,
) -> Result<Value, String> {
    let mut doc = match result.get("") {
        Some(con) => match con.op()? {
            ArgOp::Present | ArgOp::Any if con.example.is_none() => json!({}),
            _ => known_good_value(con, None).map_err(|why| format!("``: {why}"))?,
        },
        None => json!({}),
    };
    for (at, con) in result.iter().filter(|(at, _)| !at.is_empty()) {
        let v = known_good_value(con, None).map_err(|why| format!("`{at}`: {why}"))?;
        set(&mut doc, at, v).map_err(|why| format!("`{at}`: {why}"))?;
    }
    Ok(doc)
}

/// Write `v` at a JSON Pointer, creating objects on the way.
fn set(doc: &mut Value, pointer: &str, v: Value) -> Result<(), String> {
    let mut here = doc;
    let parts: Vec<String> = pointer
        .split('/')
        .skip(1)
        .map(|p| p.replace("~1", "/").replace("~0", "~"))
        .collect();
    for (i, part) in parts.iter().enumerate() {
        let Value::Object(map) = here else {
            return Err("another constraint already holds a non-object value on its path".into());
        };
        if i + 1 == parts.len() {
            map.insert(part.clone(), v);
            return Ok(());
        }
        here = map.entry(part.clone()).or_insert_with(|| json!({}));
    }
    Ok(())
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

    #[test]
    fn a_lane_two_case_gets_results_and_a_destructive_call_is_an_intent() {
        let cat = ToolCatalog::parse(&json!({
            "schema": "lighttrack-tool-catalog/1", "server": { "name": "s" },
            "tools": [
                { "name": "get", "description": "d", "input_schema": {},
                  "annotations": { "read_only": true } },
                { "name": "del", "description": "d", "input_schema": {}, "annotations": {} },
            ],
        }))
        .unwrap();
        let e = exp(json!({ "calls": [
            { "name": "get", "result": { "/pet/name": { "eq": "Rex" }, "/n": { "range": { "min": 2 } } } },
            { "name": "del" } ], "answer": "Deleted Rex." }));
        let k = known_good(&e, Some(&cat)).unwrap();
        assert_eq!(
            k.tool_calls[0].result,
            Some(json!({ "pet": { "name": "Rex" }, "n": 2.0 }))
        );
        assert!(k.tool_calls[1].intent && k.tool_calls[1].result.is_none());
        assert_eq!(k.content.as_deref(), Some("Deleted Rex."));
        let on_del =
            exp(json!({ "calls": [{ "name": "del", "result": { "/ok": { "eq": true } } }] }));
        assert!(known_good(&on_del, Some(&cat))
            .unwrap_err()
            .contains("intent"));
        // A lane-1 case is synthesised exactly as before: no result, no intent.
        let lane1 = exp(json!({ "calls": [{ "name": "del" }] }));
        let k1 = known_good(&lane1, Some(&cat)).unwrap();
        assert_eq!(
            k1.render(),
            r#"{"tool_calls":[{"name":"del","arguments":{}}]}"#
        );
    }
}
