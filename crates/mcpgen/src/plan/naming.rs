//! Tool and argument names: snake_case, one shared service prefix, unambiguous ids.

/// `findPets` → `find_pets`; `get_pets_by_petId` → `get_pets_by_pet_id`; anything outside
/// `[A-Za-z0-9]` becomes one `_`.
pub fn snake(s: &str) -> String {
    let mut out = String::new();
    let mut prev_lower = false;
    for c in s.chars() {
        if c.is_ascii_uppercase() {
            if prev_lower && !out.ends_with('_') {
                out.push('_');
            }
            out.push(c.to_ascii_lowercase());
            prev_lower = false;
        } else if c.is_ascii_alphanumeric() {
            out.push(c);
            prev_lower = true;
        } else {
            if !out.is_empty() && !out.ends_with('_') {
                out.push('_');
            }
            prev_lower = false;
        }
    }
    out.trim_matches('_').to_string()
}

/// The shared prefix for a service: `swagger-petstore` → `swagger_petstore`.
pub fn prefix(service: &str) -> String {
    let p = snake(service);
    if p.is_empty() {
        "service".into()
    } else {
        p
    }
}

/// `petstore` + `findPets` → `petstore_find_pets`. An id that already starts with the prefix is
/// not prefixed twice.
pub fn tool_name(prefix: &str, operation_id: &str) -> String {
    let op = snake(operation_id);
    if op == prefix || op.starts_with(&format!("{prefix}_")) {
        op
    } else {
        format!("{prefix}_{op}")
    }
}

/// The tool-argument name for an upstream parameter. A bare `id` is ambiguous to a model that sees
/// several tools, so it takes the singular of the path segment before it: `/projects/{id}` →
/// `project_id`.
pub fn arg_name(param: &str, path: &str) -> String {
    let s = snake(param);
    if s != "id" {
        return s;
    }
    let segs: Vec<&str> = path.split('/').filter(|x| !x.is_empty()).collect();
    let Some(pos) = segs.iter().position(|x| *x == format!("{{{param}}}")) else {
        return s;
    };
    match pos.checked_sub(1).map(|i| segs[i]) {
        Some(prev) if !prev.starts_with('{') => format!("{}_id", singular(&snake(prev))),
        _ => s,
    }
}

fn singular(w: &str) -> String {
    if let Some(stem) = w.strip_suffix("ies") {
        format!("{stem}y")
    } else if w.ends_with("ses") || w.ends_with("xes") {
        w[..w.len() - 2].to_string()
    } else if let Some(stem) = w.strip_suffix('s') {
        stem.to_string()
    } else {
        w.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_snake_prefixed_and_unambiguous() {
        assert_eq!(snake("findPets"), "find_pets");
        assert_eq!(snake("get_pets_by_petId"), "get_pets_by_pet_id");
        assert_eq!(snake("list-events.v2"), "list_events_v2");
        assert_eq!(tool_name("petstore", "findPets"), "petstore_find_pets");
        assert_eq!(tool_name("petstore", "petstore_ping"), "petstore_ping");
        assert_eq!(arg_name("id", "/v1/projects/{id}/keys"), "project_id");
        assert_eq!(arg_name("id", "/categories/{id}"), "category_id");
        assert_eq!(arg_name("petId", "/pets/{petId}"), "pet_id");
        assert_eq!(arg_name("id", "/{id}"), "id");
    }
}
