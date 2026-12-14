//! One module per tool: the plan's schemas as Python literals, annotations, and a pass-through
//! handler whose keyword-only parameters are the tool's arguments. The handler is the user's.

use serde_json::Value;

use crate::plan::PlannedTool;
use crate::render::call;
use crate::render::env::Env;
use crate::render::RenderedFile;

use super::literal::{is_parameter_name, lit, py_str};

pub(super) struct Rendered {
    /// The file stem under `src/<module>/tools/`, also its import name.
    pub(super) module: String,
    pub(super) file: RenderedFile,
}

/// Names the handler body reads; an argument of the same name would shadow them.
const BODY_NAMES: &[&str] = &["call", "shaped", "OUTPUT_SCHEMA"];

pub(super) fn render(t: &PlannedTool, env: &Env, package: &str) -> Result<Rendered, String> {
    let shape = call::shape(t, env)?;
    let props = t
        .input_schema
        .get("properties")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let required: Vec<&str> = t
        .input_schema
        .get("required")
        .and_then(Value::as_array)
        .map(|r| r.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let mut params = Vec::new();
    for (arg, schema) in &props {
        if !is_parameter_name(arg) || BODY_NAMES.contains(&arg.as_str()) {
            return Err(format!(
                "{}: argument `{arg}` cannot be a Python keyword parameter (it must be an identifier, \
                 not a keyword, not start with `_`, and not be one of {BODY_NAMES:?}); rename it in \
                 the plan or use --lang ts",
                t.name
            ));
        }
        params.push(parameter(arg, schema, required.contains(&arg.as_str())));
    }
    let signature = if params.is_empty() {
        "async def handle() -> CallToolResult:".to_string()
    } else {
        let lines: String = params.iter().map(|p| format!("    {p},\n")).collect();
        format!("async def handle(\n    *,\n{lines}) -> CallToolResult:")
    };

    let mut call = vec![
        format!("method={}", py_str(&t.method.to_ascii_uppercase())),
        format!("path={}", py_str(&t.path)),
    ];
    for (key, pairs) in [
        ("path_params", &shape.path_params),
        ("query", &shape.query),
        ("headers", &shape.headers),
        ("body", &shape.body),
    ] {
        if !pairs.is_empty() {
            let entries: Vec<String> = pairs
                .iter()
                .map(|(name, a)| format!("{}: {a}", py_str(name)))
                .collect();
            call.push(format!("{key}={{{}}}", entries.join(", ")));
        }
    }
    if !t.auth.is_empty() {
        let ids: Vec<String> = t.auth.iter().map(|a| py_str(a)).collect();
        call.push(format!("auth=[{}]", ids.join(", ")));
    }
    let mut shaped = vec!["OUTPUT_SCHEMA".to_string(), "answer".to_string()];
    if shape.format_arg {
        shaped.push("response_format".into());
    }
    if let Some(n) = &shape.next {
        shaped.push(format!("next={}", py_str(n)));
    }

    let a = &t.annotations;
    let hint = |v: Option<bool>| {
        v.map_or("None".to_string(), |b| {
            if b { "True" } else { "False" }.into()
        })
    };
    let title = t
        .title
        .as_ref()
        .map_or_else(String::new, |x| format!("    title={},\n", py_str(x)));
    let output = t
        .output_schema
        .clone()
        .unwrap_or_else(|| serde_json::json!({ "type": "object" }));
    let contents =
        format!(
        "\"\"\"Rendered from mcp/plan.json by `lt mcp new` (operation `{op}`: {method} {path}).\n\
         Yours to edit: the handler is a pass-through to the upstream API.\"\"\"\n\n\
         from typing import Any\n\n\
         from mcp.types import CallToolResult, ToolAnnotations\n\n\
         from ..result import guarded, shaped\n\
         from ..tooling import define\n\
         from ..upstream import call\n\n\
         NAME = {name}\n\n\
         INPUT_SCHEMA: dict[str, Any] = {input}\n\n\
         OUTPUT_SCHEMA: dict[str, Any] = {output}\n\n\n\
         @guarded\n\
         {signature}\n\
         \x20   answer = await call(\n{call}\
         \x20   )\n\
         \x20   return shaped({shaped})\n\n\n\
         TOOL = define(\n\
         \x20   handle,\n\
         \x20   name=NAME,\n\
         {title}\
         \x20   description={description},\n\
         \x20   input_schema=INPUT_SCHEMA,\n\
         \x20   output_schema=OUTPUT_SCHEMA,\n\
         \x20   annotations=ToolAnnotations(\n\
         \x20       read_only_hint={ro},\n\
         \x20       destructive_hint={de},\n\
         \x20       idempotent_hint={id},\n\
         \x20       open_world_hint={ow},\n\
         \x20   ),\n\
         )\n",
        op = t.operation,
        method = t.method.to_ascii_uppercase(),
        path = t.path,
        name = py_str(&t.name),
        input = lit(&t.input_schema, 0),
        output = lit(&output, 0),
        call = call.iter().map(|c| format!("        {c},\n")).collect::<String>(),
        shaped = shaped.join(", "),
        description = py_str(&t.description),
        ro = hint(a.read_only),
        de = hint(a.destructive),
        id = hint(a.idempotent),
        ow = hint(a.open_world),
    );
    let mut module: String = t
        .name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect();
    if module.starts_with(|c: char| c.is_ascii_digit()) || super::literal::is_keyword(&module) {
        module.insert(0, 't');
        module.insert(1, '_');
    }
    Ok(Rendered {
        file: RenderedFile {
            path: format!("src/{package}/tools/{module}.py"),
            contents,
        },
        module,
    })
}

/// `name: annotation[ = default]` for one argument.
fn parameter(name: &str, schema: &Value, required: bool) -> String {
    let base = annotation(schema);
    match schema.get("default") {
        Some(Value::Null) => format!("{name}: {} = None", optional(&base)),
        Some(d) => format!("{name}: {base} = {}", lit(d, 4)),
        None if required => format!("{name}: {base}"),
        None => format!("{name}: {} = None", optional(&base)),
    }
}

/// The value type the handler receives; the published schema, not this, is what is enforced.
fn annotation(schema: &Value) -> String {
    let types: Vec<&str> = match schema.get("type") {
        Some(Value::String(t)) => vec![t.as_str()],
        Some(Value::Array(ts)) => ts.iter().filter_map(Value::as_str).collect(),
        _ => Vec::new(),
    };
    let nullable = types.contains(&"null") || schema.get("nullable") == Some(&Value::Bool(true));
    let concrete: Vec<&str> = types.into_iter().filter(|t| *t != "null").collect();
    let base = match concrete.as_slice() {
        ["string"] => "str",
        ["integer"] => "int",
        // `int | float`, not `float`: pydantic would turn `5` into `5.0`, and the API would see it.
        ["number"] => "int | float",
        ["boolean"] => "bool",
        ["array"] => "list[Any]",
        ["object"] => "dict[str, Any]",
        _ => "Any",
    };
    if nullable {
        optional(base)
    } else {
        base.to_string()
    }
}

fn optional(base: &str) -> String {
    if base == "Any" || base.ends_with("| None") {
        base.to_string()
    } else {
        format!("{base} | None")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parameters_follow_the_schema() {
        let p = |s: Value, req: bool| parameter("x", &s, req);
        assert_eq!(p(json!({"type": "string"}), true), "x: str");
        assert_eq!(p(json!({"type": "string"}), false), "x: str | None = None");
        assert_eq!(
            p(json!({"type": "integer", "default": 20}), false),
            "x: int = 20"
        );
        assert_eq!(p(json!({"type": "number"}), true), "x: int | float");
        assert_eq!(
            p(json!({"type": ["string", "null"]}), true),
            "x: str | None"
        );
        assert_eq!(p(json!({"enum": ["a", "b"]}), false), "x: Any = None");
        assert_eq!(
            p(json!({"type": "array", "default": ["a"]}), false),
            "x: list[Any] = [\"a\"]"
        );
    }
}
