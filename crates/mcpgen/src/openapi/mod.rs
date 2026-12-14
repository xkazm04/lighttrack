//! OpenAPI 3.0 / 3.1 → [`Inventory`]. JSON or YAML; local `$ref`s only; Swagger 2.0 refused by
//! name. The result is a pure function of the document text: operations are sorted by path and
//! method, and the source is identified by its sha256, so two scans of one file are byte-identical.

mod paging;
mod params;
mod refs;

use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::inventory::{AuthScheme, Inventory, Operation, Service, Source, INVENTORY_SCHEMA};
use params::text;

/// HTTP methods an operation may use, in the order operations of one path are listed.
const METHODS: &[&str] = &["get", "post", "put", "patch", "delete"];

/// Parse `text` (JSON or YAML) and scan it. `reference` is what the inventory records as the
/// source (a file path or URL); `kind` is `openapi` or `lighttrack`.
pub fn scan(text: &str, reference: &str, kind: &str) -> Result<Inventory, String> {
    let doc: Value = if text.trim_start().starts_with('{') {
        serde_json::from_str(text).map_err(|e| format!("not valid JSON: {e}"))?
    } else {
        serde_norway::from_str(text).map_err(|e| format!("not valid YAML: {e}"))?
    };
    scan_value(&doc, &digest(text), reference, kind)
}

/// Scan an already-parsed document whose source text hashes to `digest`.
pub fn scan_value(
    doc: &Value,
    digest: &str,
    reference: &str,
    kind: &str,
) -> Result<Inventory, String> {
    let version = doc.get("openapi").and_then(Value::as_str).unwrap_or("");
    if !(version.starts_with("3.0") || version.starts_with("3.1")) {
        let what = match doc.get("swagger") {
            Some(_) => "Swagger 2.0 is not supported; convert it to OpenAPI 3 first".to_string(),
            None => format!("`openapi: {version}` is not 3.0 or 3.1"),
        };
        return Err(what);
    }
    let name = service_name(doc);
    let auth = schemes(doc, &name);
    let default_security = doc.get("security");
    let mut operations = Vec::new();
    let paths = doc
        .get("paths")
        .and_then(Value::as_object)
        .ok_or("the document has no `paths`")?;
    let mut keys: Vec<&String> = paths.keys().collect();
    keys.sort();
    for path in keys {
        let item = refs::resolve(doc, &paths[path])?;
        for method in METHODS {
            if let Some(op) = item.get(*method) {
                operations.push(operation(doc, path, method, &item, op, default_security)?);
            }
        }
    }
    let mut seen = std::collections::BTreeSet::new();
    for o in &operations {
        if !seen.insert(o.id.as_str()) {
            return Err(format!("operationId `{}` is used twice", o.id));
        }
    }
    Ok(Inventory {
        schema: INVENTORY_SCHEMA.to_string(),
        source: Source {
            kind: kind.to_string(),
            reference: reference.to_string(),
            digest: digest.to_string(),
            scanned_at: None,
        },
        service: Service {
            name,
            base_url: doc
                .pointer("/servers/0/url")
                .and_then(Value::as_str)
                .map(str::to_string),
            auth,
        },
        operations,
    })
}

/// sha256 of the source text, hex. Line endings are normalised first, so a checkout that turned
/// LF into CRLF does not look like a different document.
pub fn digest(text: &str) -> String {
    Sha256::digest(text.replace("\r\n", "\n").as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn operation(
    doc: &Value,
    path: &str,
    method: &str,
    item: &Value,
    op: &Value,
    default_security: Option<&Value>,
) -> Result<Operation, String> {
    let at = format!("{} {path}", method.to_uppercase());
    let ps = params::params(doc, item, op).map_err(|e| format!("{at}: {e}"))?;
    let (body, body_required) = params::body(doc, op).map_err(|e| format!("{at}: {e}"))?;
    let response = params::response(doc, op).map_err(|e| format!("{at}: {e}"))?;
    let upper = method.to_uppercase();
    let flag = |k: &str| op.get(k).and_then(Value::as_bool);
    let destructive = flag("x-destructive").unwrap_or(upper == "DELETE");
    let idempotent =
        flag("x-idempotent").unwrap_or(matches!(upper.as_str(), "GET" | "PUT" | "DELETE"));
    let paging = paging::detect(&upper, &ps, response.as_ref());
    Ok(Operation {
        id: text(op, "operationId").unwrap_or_else(|| derived_id(method, path)),
        summary: text(op, "summary"),
        description: text(op, "description"),
        tags: op
            .get("tags")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|t| t.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default(),
        params: ps,
        body,
        body_required,
        response,
        auth: security(op.get("security").or(default_security)),
        paging,
        mutating: upper != "GET",
        destructive,
        idempotent,
        deprecated: flag("deprecated").unwrap_or(false),
        source_ref: format!(
            "#/paths/{}/{method}",
            path.replace('~', "~0").replace('/', "~1")
        ),
        method: upper,
        path: path.to_string(),
    })
}

/// `get /pets/{petId}` → `get_pets_by_petId`.
fn derived_id(method: &str, path: &str) -> String {
    let mut parts = vec![method.to_string()];
    for seg in path.split('/').filter(|s| !s.is_empty()) {
        match seg.strip_prefix('{').and_then(|s| s.strip_suffix('}')) {
            Some(p) => parts.push(format!("by_{p}")),
            None => parts.push(seg.replace(['-', '.'], "_")),
        }
    }
    parts.join("_")
}

/// The service's short name: the slugged `info.title`, with a trailing `-api` dropped.
fn service_name(doc: &Value) -> String {
    let title = doc
        .pointer("/info/title")
        .and_then(Value::as_str)
        .unwrap_or("service");
    let mut slug = String::new();
    for c in title.chars() {
        if c.is_ascii_alphanumeric() {
            slug.push(c.to_ascii_lowercase());
        } else if !slug.ends_with('-') {
            slug.push('-');
        }
    }
    let slug = slug.trim_matches('-').to_string();
    let slug = slug.strip_suffix("-api").unwrap_or(&slug).to_string();
    if slug.is_empty() {
        "service".into()
    } else {
        slug
    }
}

fn schemes(doc: &Value, service: &str) -> Vec<AuthScheme> {
    let Some(map) = doc
        .pointer("/components/securitySchemes")
        .and_then(Value::as_object)
    else {
        return Vec::new();
    };
    let mut ids: Vec<&String> = map.keys().collect();
    ids.sort();
    ids.into_iter()
        .map(|id| {
            let s = &map[id];
            let kind = match s.get("type").and_then(Value::as_str).unwrap_or("") {
                "apiKey" => "api_key",
                "http" => "http",
                "oauth2" => "oauth2",
                "openIdConnect" => "open_id_connect",
                other => other,
            };
            AuthScheme {
                id: id.clone(),
                kind: kind.to_string(),
                scheme: text(s, "scheme").map(|v| v.to_lowercase()),
                location: text(s, "in"),
                name: text(s, "name"),
                env: env_name(service, id),
            }
        })
        .collect()
}

/// `petstore` + `api_key` → `PETSTORE_API_KEY`; camelCase ids are split (`bearerAuth` → `BEARER_AUTH`).
pub(crate) fn env_name(service: &str, id: &str) -> String {
    let mut out = String::new();
    let mut prev_lower = false;
    for c in format!("{service}_{id}").chars() {
        if c.is_ascii_uppercase() && prev_lower {
            out.push('_');
        }
        prev_lower = c.is_ascii_lowercase() || c.is_ascii_digit();
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_uppercase());
        } else if !out.ends_with('_') {
            out.push('_');
        }
    }
    out
}

fn security(sec: Option<&Value>) -> Vec<String> {
    let mut ids: Vec<String> = sec
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_object)
        .flat_map(|m| m.keys().cloned())
        .collect();
    ids.sort();
    ids.dedup();
    ids
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_derive_deterministically() {
        assert_eq!(derived_id("get", "/pets/{petId}"), "get_pets_by_petId");
        assert_eq!(env_name("petstore", "api_key"), "PETSTORE_API_KEY");
        assert_eq!(env_name("acme", "bearerAuth"), "ACME_BEARER_AUTH");
    }

    #[test]
    fn swagger_two_is_refused_by_name() {
        let e = scan("{\"swagger\": \"2.0\"}", "x", "openapi").unwrap_err();
        assert!(e.contains("Swagger 2.0"), "{e}");
    }
}
