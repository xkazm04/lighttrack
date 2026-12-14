//! How a tool's arguments map onto its upstream request, independent of the template language:
//! the plan's bindings sorted by location, the paging parameter, and whether `response_format`
//! passes through. A binding the schema cannot satisfy is refused here, once for every language.

use serde_json::Value;

use crate::plan::PlannedTool;
use crate::Paging;

use super::env::Env;

/// `(upstream name, argument)` pairs per request location.
pub(crate) struct Shape {
    pub(crate) path_params: Vec<(String, String)>,
    pub(crate) query: Vec<(String, String)>,
    pub(crate) headers: Vec<(String, String)>,
    pub(crate) body: Vec<(String, String)>,
    /// The body field or header carrying the next cursor, when cursor paging is fully wired.
    pub(crate) next: Option<String>,
    /// The tool takes `response_format` and the plan says it shapes the answer.
    pub(crate) format_arg: bool,
}

pub(crate) fn shape(t: &PlannedTool, env: &Env) -> Result<Shape, String> {
    let props = t
        .input_schema
        .get("properties")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let has = |arg: &str| props.contains_key(arg);
    let mut s = Shape {
        path_params: Vec::new(),
        query: Vec::new(),
        headers: Vec::new(),
        body: Vec::new(),
        next: None,
        format_arg: t.response_format && has("response_format"),
    };
    for b in &t.bindings {
        if !has(&b.arg) {
            return Err(format!(
                "{}: binding for `{}` names no argument in its input schema",
                t.name, b.arg
            ));
        }
        let entry = (b.name.clone(), b.arg.clone());
        match b.location.as_str() {
            "path" => s.path_params.push(entry),
            "query" => s.query.push(entry),
            "header" => s.headers.push(entry),
            "body" => s.body.push(entry),
            other => return Err(format!("{}: binding `{}` is `in: {other}`", t.name, b.arg)),
        }
    }
    let bound = |param: &str| t.bindings.iter().any(|b| b.arg == param);
    match &t.paging {
        Paging::Cursor { param, next } if has(param) => {
            if !bound(param) {
                s.query.push((param.clone(), param.clone()));
            }
            s.next = next.clone();
        }
        Paging::Offset { param } | Paging::Page { param } if has(param) && !bound(param) => {
            s.query.push((param.clone(), param.clone()));
        }
        _ => {}
    }
    for id in &t.auth {
        if env.scheme(id).is_none() {
            return Err(format!(
                "{}: auth `{id}` is not a security scheme of the server",
                t.name
            ));
        }
    }
    Ok(s)
}
