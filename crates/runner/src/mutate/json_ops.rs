//! Operators on JSON-document cases: any spec whose `expected` is an object or array, checked by
//! `exact` / `json_valid` dimensions with a `path`. The known-good answer is the document itself.
//!
//! - `json/field_drop`: one leaf removed (an object key, or an array element);
//! - `json/label_swap`: one scalar leaf replaced — a string by the value another case has at the
//!   same pointer when one differs (the realistic confusion), else by a sentinel; a number by
//!   another number; a boolean by its negation.

use serde_json::{json, Value};

use super::Mutant;

/// Every scalar leaf's JSON Pointer, in document order.
fn leaves(v: &Value, at: String, out: &mut Vec<String>) {
    match v {
        Value::Object(o) => {
            for (k, x) in o {
                let key = k.replace('~', "~0").replace('/', "~1");
                leaves(x, format!("{at}/{key}"), out);
            }
        }
        Value::Array(a) => {
            for (i, x) in a.iter().enumerate() {
                leaves(x, format!("{at}/{i}"), out);
            }
        }
        _ if !at.is_empty() => out.push(at),
        _ => {}
    }
}

/// `doc` with the leaf at `ptr` removed.
fn without(doc: &Value, ptr: &str) -> Option<Value> {
    let (parent, last) = ptr.rsplit_once('/')?;
    let mut d = doc.clone();
    let last = last.replace("~1", "/").replace("~0", "~");
    match d.pointer_mut(parent)? {
        Value::Object(o) => {
            o.remove(&last)?;
        }
        Value::Array(a) => {
            let i: usize = last.parse().ok()?;
            (i < a.len()).then(|| a.remove(i))?;
        }
        _ => return None,
    }
    Some(d)
}

/// A different scalar for the leaf at `ptr`: another case's value there when it differs.
fn swapped(doc: &Value, ptr: &str, me: usize, docs: &[Option<Value>]) -> Option<Value> {
    let cur = doc.pointer(ptr)?;
    let other = docs
        .iter()
        .enumerate()
        .filter(|(j, _)| *j != me)
        .filter_map(|(_, d)| d.as_ref()?.pointer(ptr))
        .find(|v| *v != cur && !v.is_object() && !v.is_array());
    Some(match (cur, other) {
        (_, Some(o)) => o.clone(),
        (Value::Bool(b), None) => json!(!b),
        (Value::Number(n), None) => json!(n.as_f64().unwrap_or(0.0) + 1.0),
        _ => json!("zz-mutant"),
    })
}

/// Every mutant of one JSON-document case (`me` is its index into `docs`).
pub(crate) fn mutants(
    doc: &Value,
    me: usize,
    docs: &[Option<Value>],
    per_case: usize,
) -> Vec<Mutant> {
    let mut ptrs = Vec::new();
    leaves(doc, String::new(), &mut ptrs);
    let mut out = Vec::new();
    for p in ptrs.iter().take(per_case) {
        if let Some(d) = without(doc, p) {
            out.push(Mutant {
                operator: "json/field_drop",
                what: format!("{p} dropped"),
                output: d.to_string(),
            });
        }
    }
    for p in ptrs.iter().take(per_case) {
        let Some(new) = swapped(doc, p, me, docs) else {
            continue;
        };
        let mut d = doc.clone();
        if let Some(slot) = d.pointer_mut(p) {
            let was = std::mem::replace(slot, new.clone());
            out.push(Mutant {
                operator: "json/label_swap",
                what: format!("{p}: {was} -> {new}"),
                output: d.to_string(),
            });
        }
    }
    out
}
