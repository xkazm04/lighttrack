//! `spec_digest`: sha256 over the canonical JSON of what a spec measures — rubric, targets (as
//! resolved, prompt *text* not path), cases, judge. A baseline carries it, and a baseline is only
//! seeded into a run whose spec hashes the same, because pairing two runs that measured different
//! things would attribute the difference to the model.

use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use super::ResolvedSpec;

/// The digest of `spec`, with `default_judge` standing in for an unnamed judge.
pub(crate) fn spec_digest(spec: &ResolvedSpec, default_judge: &str) -> String {
    let mut doc = json!({
        // The rubric's name is a label, not a measurement: renaming it must not orphan a baseline.
        "rubric": { "threshold": spec.rubric.threshold, "dimensions": spec.rubric.dimensions },
        "targets": spec.targets,
        "cases": spec.cases,
        "judge": spec.identity_judge(default_judge),
    });
    // An event-sourced case is in the digest as the file states it — the event and the sha256 its
    // input must hash to — so the digest is a function of the file alone, whichever server the
    // run reaches. The key is absent when no case names an event: a spec without one digests
    // exactly as it did before the key existed.
    if !spec.sources.is_empty() {
        doc["sources"] = json!(spec.sources);
    }
    let mut hasher = Sha256::new();
    hasher.update(canonical(&doc).as_bytes());
    hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The `try` ledger's family: [`spec_digest`] with each target's catalog reduced to its sorted tool
/// names. Rewriting a tool's description — the thing `try` exists to tune — stays one family;
/// adding or renaming a tool, or touching cases, rubric or judge, starts a new one.
pub(crate) fn family_digest(spec: &ResolvedSpec, default_judge: &str) -> String {
    let targets: Vec<Value> = spec
        .targets
        .iter()
        .map(|t| {
            let mut v = json!(t);
            if let Some(cat) = &t.tools {
                v["tools"] = json!(cat.sorted_names());
            }
            v
        })
        .collect();
    let doc = json!({
        "rubric": { "threshold": spec.rubric.threshold, "dimensions": spec.rubric.dimensions },
        "targets": targets,
        "cases": spec.cases,
        "judge": spec.identity_judge(default_judge),
    });
    let mut hasher = Sha256::new();
    hasher.update(canonical(&doc).as_bytes());
    hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Compact JSON with every object's keys sorted, so the digest is a function of the content and
/// not of map iteration order (which a `preserve_order` feature anywhere in the build would flip).
pub(crate) fn canonical(v: &Value) -> String {
    match v {
        Value::Object(m) => {
            let mut keys: Vec<&String> = m.keys().collect();
            keys.sort();
            let body: Vec<String> = keys
                .into_iter()
                .map(|k| format!("{}:{}", Value::String(k.clone()), canonical(&m[k])))
                .collect();
            format!("{{{}}}", body.join(","))
        }
        Value::Array(a) => format!(
            "[{}]",
            a.iter().map(canonical).collect::<Vec<_>>().join(",")
        ),
        other => other.to_string(),
    }
}
