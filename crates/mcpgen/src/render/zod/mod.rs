//! JSON Schema (the subset a plan carries) as zod v4 source.
//!
//! The schema a client lists is what the SDK derives back from this zod, so the emitter aims for a
//! round trip: every node ends in `.meta({...})` carrying its description (and `format`, `title`,
//! `examples`), and an integer the plan left unbounded gets `minimum: undefined` / `maximum:
//! undefined` there, because `z.int()` alone lists zod's safe-integer range (±9007199254740991)
//! as if the API had said so. Anything outside the subset becomes `z.unknown()` with its
//! description kept.

use serde_json::{Map, Value};

use super::{js_key, js_str};

/// Input objects that forbid extra keys become `z.strictObject` (unknown arguments are an
/// `isError`); output objects are always `z.object`, which strips extras for `concise` answers
/// rather than failing on an API that added a field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mode {
    Input,
    Output,
}

/// A whole schema, top level included, as one zod expression.
pub(crate) fn emit(schema: &Value, mode: Mode, indent: usize) -> String {
    let (code, meta) = node(schema, mode, indent);
    with_meta(code, &meta)
}

/// The zod expression for `schema` before `.meta(...)`, and the meta entries it needs.
fn node(schema: &Value, mode: Mode, indent: usize) -> (String, Vec<(String, String)>) {
    let Some(o) = schema.as_object() else {
        return ("z.unknown()".into(), Vec::new());
    };
    let mut meta = Vec::new();
    for k in ["description", "title", "format"] {
        if let Some(s) = o.get(k).and_then(Value::as_str) {
            meta.push((k.to_string(), js_str(s)));
        }
    }
    if let Some(ex) = o.get("examples").filter(|v| v.is_array()) {
        meta.push(("examples".into(), ex.to_string()));
    }

    let (types, nullable) = types_of(o);
    let code = if let Some(c) = o.get("const") {
        format!("z.literal({c})")
    } else if let Some(vals) = o.get("enum").and_then(Value::as_array) {
        enum_code(vals)
    } else if let Some(alts) = o
        .get("anyOf")
        .or_else(|| o.get("oneOf"))
        .and_then(Value::as_array)
    {
        union(alts.iter().map(|a| emit(a, mode, indent)).collect())
    } else if let Some([only]) = o.get("allOf").and_then(Value::as_array).map(Vec::as_slice) {
        let (c, inner) = node(only, mode, indent);
        let fresh: Vec<_> = inner
            .into_iter()
            .filter(|(k, _)| !meta.iter().any(|(mk, _)| mk == k))
            .collect();
        meta.extend(fresh);
        c
    } else {
        let alts: Vec<String> = types
            .iter()
            .map(|t| typed(t, o, mode, indent, &mut meta))
            .collect();
        match alts.len() {
            0 if o.contains_key("properties") => typed("object", o, mode, indent, &mut meta),
            0 => "z.unknown()".into(),
            _ => union(alts),
        }
    };
    let code = if nullable {
        format!("{code}.nullable()")
    } else {
        code
    };
    (code, meta)
}

/// `type` as a list, with `null` pulled out as a nullable flag.
fn types_of(o: &Map<String, Value>) -> (Vec<String>, bool) {
    let raw: Vec<String> = match o.get("type") {
        Some(Value::String(t)) => vec![t.clone()],
        Some(Value::Array(ts)) => ts
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect(),
        _ => Vec::new(),
    };
    let nullable = raw.iter().any(|t| t == "null") && raw.len() > 1;
    let types = if nullable {
        raw.into_iter().filter(|t| t != "null").collect()
    } else {
        raw
    };
    (types, nullable)
}

fn typed(
    t: &str,
    o: &Map<String, Value>,
    mode: Mode,
    indent: usize,
    meta: &mut Vec<(String, String)>,
) -> String {
    let num = |k: &str| o.get(k).filter(|v| v.is_number()).map(Value::to_string);
    let uint = |k: &str| o.get(k).and_then(Value::as_u64);
    match t {
        "string" => {
            let mut c = String::from("z.string()");
            if let Some(n) = uint("minLength") {
                c.push_str(&format!(".min({n})"));
            }
            if let Some(n) = uint("maxLength") {
                c.push_str(&format!(".max({n})"));
            }
            if let Some(p) = o.get("pattern").and_then(Value::as_str) {
                c.push_str(&format!(".regex(new RegExp({}))", js_str(p)));
            }
            c
        }
        "integer" | "number" => {
            let mut c = String::from(if t == "integer" {
                "z.int()"
            } else {
                "z.number()"
            });
            let lower = bound(
                &mut c,
                num("minimum"),
                num("exclusiveMinimum"),
                ".min",
                ".gt",
            );
            let upper = bound(
                &mut c,
                num("maximum"),
                num("exclusiveMaximum"),
                ".max",
                ".lt",
            );
            if t == "integer" {
                if !lower {
                    meta.push(("minimum".into(), "undefined".into()));
                }
                if !upper {
                    meta.push(("maximum".into(), "undefined".into()));
                }
            }
            c
        }
        "boolean" => "z.boolean()".into(),
        "null" => "z.null()".into(),
        "array" => {
            let items = o
                .get("items")
                .map_or_else(|| "z.unknown()".into(), |i| emit(i, mode, indent));
            let mut c = format!("z.array({items})");
            if let Some(n) = uint("minItems") {
                c.push_str(&format!(".min({n})"));
            }
            if let Some(n) = uint("maxItems") {
                c.push_str(&format!(".max({n})"));
            }
            c
        }
        "object" => object(o, mode, indent),
        _ => "z.unknown()".into(),
    }
}

/// Append the inclusive or exclusive bound; returns whether the side is bounded.
fn bound(c: &mut String, incl: Option<String>, excl: Option<String>, m: &str, x: &str) -> bool {
    match (incl, excl) {
        (Some(n), _) => c.push_str(&format!("{m}({n})")),
        (None, Some(n)) => c.push_str(&format!("{x}({n})")),
        (None, None) => return false,
    }
    true
}

fn object(o: &Map<String, Value>, mode: Mode, indent: usize) -> String {
    let extra = o.get("additionalProperties");
    let ctor = match (mode, extra) {
        (Mode::Input, Some(Value::Bool(false))) => "z.strictObject",
        (_, Some(Value::Bool(true)) | Some(Value::Object(_))) => "z.looseObject",
        _ => "z.object",
    };
    let props = o.get("properties").and_then(Value::as_object);
    let Some(props) = props.filter(|p| !p.is_empty()) else {
        let ctor = if ctor == "z.strictObject" {
            ctor
        } else {
            "z.looseObject"
        };
        return format!("{ctor}({{}})");
    };
    let required: Vec<&str> = o
        .get("required")
        .and_then(Value::as_array)
        .map(|r| r.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let pad = "  ".repeat(indent + 1);
    let mut s = format!("{ctor}({{\n");
    for (k, v) in props {
        let (mut code, meta) = node(v, mode, indent + 1);
        if let Some(d) = v.get("default") {
            code.push_str(&format!(".default({d})"));
        } else if !required.contains(&k.as_str()) {
            code.push_str(".optional()");
        }
        s.push_str(&format!(
            "{pad}{}: {},\n",
            js_key(k),
            with_meta(code, &meta)
        ));
    }
    s.push_str(&format!("{}}})", "  ".repeat(indent)));
    s
}

fn enum_code(vals: &[Value]) -> String {
    if !vals.is_empty() && vals.iter().all(Value::is_string) {
        let items: Vec<String> = vals.iter().map(Value::to_string).collect();
        return format!("z.enum([{}])", items.join(", "));
    }
    union(vals.iter().map(|v| format!("z.literal({v})")).collect())
}

fn union(alts: Vec<String>) -> String {
    match alts.len() {
        0 => "z.unknown()".into(),
        1 => alts.into_iter().next().unwrap_or_default(),
        _ => format!("z.union([{}])", alts.join(", ")),
    }
}

fn with_meta(code: String, meta: &[(String, String)]) -> String {
    if meta.is_empty() {
        return code;
    }
    let entries: Vec<String> = meta.iter().map(|(k, v)| format!("{k}: {v}")).collect();
    format!("{code}.meta({{ {} }})", entries.join(", "))
}

#[cfg(test)]
mod tests;
