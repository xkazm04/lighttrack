//! The checks that ask the API: reachable and which version, auth mode, what the configured key
//! is, whether the project exists, and how much traffic nothing can price.

use serde_json::Value;

use super::check::Check;
use super::probe::{self, Api, AuthMode, Reply, DOWN_FIX, LT_VERSION};

const ADMIN_FIX: &str = "rerun with the admin key: `lt --key <admin-key> doctor`";

/// The API line, and whether the API answered at all (the other remote checks need it to).
pub(crate) fn api_check(api: &Api) -> (Check, bool) {
    let r = match api.get("/health", None) {
        Ok(r) => r,
        Err(e) => {
            let detail = format!(
                "unreachable at {}: {e} (remaining API checks skipped)",
                api.base()
            );
            return (Check::fail("api", detail, DOWN_FIX), false);
        }
    };
    if r.status == 503 {
        let members = r.json()["members"].to_string();
        let detail = format!("{} is up but degraded: {members}", api.base());
        let fix = "check the store the API was started against (LIGHTTRACK_DATABASE_URL / \
                   LIGHTTRACK_DB) and the API's log";
        return (Check::fail("api", detail, fix), true);
    }
    if !r.success() {
        let detail = format!("{} answered /health with HTTP {}", api.base(), r.status);
        let fix = "check that --base / LIGHTTRACK_URL points at a LightTrack API";
        return (Check::fail("api", detail, fix), false);
    }
    let check = match probe::api_version(api) {
        Some(v) if v == LT_VERSION => Check::ok("api", format!("{} up, version {v}", api.base())),
        Some(v) => Check::warn(
            "api",
            format!("{} up, version {v}; this lt is {LT_VERSION}", api.base()),
            "upgrade whichever side is older so they match (README \"Install\")",
        ),
        None => Check::ok("api", format!("{} up (version not published)", api.base())),
    };
    (check, true)
}

pub(crate) fn auth_check(mode: &AuthMode) -> Check {
    match mode {
        AuthMode::Enforced => Check::ok("auth", "enforced: every call needs a key"),
        AuthMode::Dev => Check::warn(
            "auth",
            "dev mode: every request is served as an admin, with or without a key",
            "before anything but localhost can reach it, restart the API with \
             LIGHTTRACK_AUTH_MODE=enforced and LIGHTTRACK_ADMIN_KEY=<secret>, then \
             `lt --key <admin-key> init --force` to mint this directory a project key",
        ),
        AuthMode::Unknown(why) => Check::warn(
            "auth",
            format!("could not tell the auth mode: {why}"),
            "check the API log; `lt capabilities` with and without --key shows how it answers",
        ),
    }
}

pub(crate) fn key_check(api: &Api, key: Option<&str>, mode: &AuthMode) -> Check {
    let Some(key) = key else {
        return match mode {
            AuthMode::Enforced => Check::fail(
                "key",
                "no key set, and this API refuses unkeyed calls",
                "export LIGHTTRACK_KEY=<admin or read-scoped key>, or pass --key",
            ),
            _ => Check::ok("key", "none set (dev mode needs none)"),
        };
    };
    // Listing projects is admin-only, so its answer separates admin, project key and unknown key.
    let admin = match api.get("/v1/projects", Some(key)) {
        Ok(r) => r,
        Err(e) => return Check::warn("key", format!("not checked: {e}"), DOWN_FIX),
    };
    let read = (admin.status == 403 && admin.code().as_deref() == Some("forbidden"))
        .then(|| api.get("/v1/capabilities", Some(key)).ok())
        .flatten();
    key_verdict(mode, &admin, read.as_ref())
}

/// Classify the key from the admin probe, and (for a project key) a read probe.
pub(crate) fn key_verdict(mode: &AuthMode, admin: &Reply, read: Option<&Reply>) -> Check {
    match (admin.status, admin.code().as_deref()) {
        (200, _) if *mode == AuthMode::Dev => Check::ok(
            "key",
            "accepted, but dev mode accepts any token: validity is only checked under enforced auth",
        ),
        (200, _) => Check::ok("key", "admin key"),
        (401, Some("key_expired")) => Check::fail(
            "key",
            format!("expired: {}", admin.message()),
            "rotate it with the admin key: `lt --key <admin-key> keys rotate --project <id> <key-id>`",
        ),
        (401, _) => Check::fail(
            "key",
            "rejected: this API does not know the key",
            "mint one with the admin key (`lt --key <admin-key> keys create --project <id> --name \
             <name> --scope read`), or unset LIGHTTRACK_KEY",
        ),
        (403, Some("project_disabled")) => Check::fail(
            "key",
            admin.message(),
            "re-enable the project: `lt --key <admin-key> projects update <id> --enable`",
        ),
        (403, _) => match read {
            Some(r) if r.success() => Check::ok(
                "key",
                "project key with read scope (project and key management need the admin key)",
            ),
            Some(r) => Check::warn(
                "key",
                format!("project key that cannot read: {}", r.message()),
                "that key is for your app's ingest; for lt use an admin or read-scoped key: \
                 `lt --key <admin-key> doctor`",
            ),
            None => Check::warn("key", "project key; its scopes could not be read", ADMIN_FIX),
        },
        (s, _) => Check::warn(
            "key",
            format!("unexpected HTTP {s}: {}", admin.message()),
            ADMIN_FIX,
        ),
    }
}

pub(crate) fn project_check(api: &Api, key: Option<&str>, id: &str) -> Check {
    let r = match api.get("/v1/projects", key) {
        Ok(r) => r,
        Err(e) => return Check::warn("project", format!("not checked: {e}"), DOWN_FIX),
    };
    if !r.success() {
        return Check::warn(
            "project",
            format!(
                "'{id}' not checked: listing projects needs the admin key ({})",
                r.message()
            ),
            format!("`lt --key <admin-key> doctor --project {id}`"),
        );
    }
    let list = r.json();
    let found = list
        .as_array()
        .and_then(|ps| ps.iter().find(|p| p["id"].as_str() == Some(id)));
    match found {
        None => Check::fail(
            "project",
            format!("'{id}' does not exist on this API"),
            format!("`lt init --project {id}` (creates it and writes .env.lighttrack)"),
        ),
        Some(p) if p["enabled"] == Value::Bool(false) => Check::warn(
            "project",
            format!("'{id}' exists but is disabled: its keys open nothing"),
            format!("`lt projects update {id} --enable`"),
        ),
        Some(_) => Check::ok("project", format!("'{id}' exists")),
    }
}

pub(crate) fn unpriced_check(api: &Api, key: Option<&str>, project: Option<&str>) -> Check {
    let path = crate::prices::unpriced_path(&project.map(str::to_string), &None);
    let r = match api.get(&path, key) {
        Ok(r) => r,
        Err(e) => return Check::warn("prices", format!("not checked: {e}"), DOWN_FIX),
    };
    if r.status == 501 {
        return Check::ok("prices", "unpriced ledger not served by this store backend");
    }
    if !r.success() {
        return Check::warn(
            "prices",
            format!("not checked: HTTP {} ({})", r.status, r.message()),
            ADMIN_FIX,
        );
    }
    unpriced_verdict(&r.json(), project)
}

pub(crate) fn unpriced_verdict(body: &Value, project: Option<&str>) -> Check {
    let calls = body["unpriced_calls"].as_u64().unwrap_or(0);
    let models = body["models"].as_array().map_or(0, Vec::len);
    if calls == 0 {
        return Check::ok("prices", "every recent call was priced");
    }
    let scope = project.map_or(String::new(), |p| format!(" --project {p}"));
    Check::warn(
        "prices",
        format!(
            "{calls} recent call{} across {models} model{} {} no price: costs are a floor",
            plural(calls),
            plural(models as u64),
            if calls == 1 { "has" } else { "have" }
        ),
        format!(
            "`lt prices unpriced{scope}` names them; add each rate with PUT \
             /v1/prices/<provider>/<model>?fill_unpriced=1"
        ),
    )
}

fn plural(n: u64) -> &'static str {
    if n == 1 {
        ""
    } else {
        "s"
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::doctor::check::Status;

    fn reply(status: u16, code: &str) -> Reply {
        Reply {
            status,
            body: json!({"error": {"code": code, "message": "m"}}).to_string(),
        }
    }

    #[test]
    fn the_admin_probe_separates_admin_project_and_unknown_keys() {
        let ok = Reply {
            status: 200,
            body: "[]".into(),
        };
        let enforced = AuthMode::Enforced;
        assert_eq!(key_verdict(&enforced, &ok, None).detail, "admin key");
        let unknown = key_verdict(&enforced, &reply(401, "unauthorized"), None);
        assert_eq!(unknown.status, Status::Fail);
        let expired = key_verdict(&enforced, &reply(401, "key_expired"), None);
        assert!(expired.fix.as_deref().is_some_and(|f| f.contains("rotate")));
        let ingest_only = key_verdict(
            &enforced,
            &reply(403, "forbidden"),
            Some(&reply(403, "forbidden")),
        );
        assert_eq!(ingest_only.status, Status::Warn);
        let read = key_verdict(&enforced, &reply(403, "forbidden"), Some(&ok));
        assert_eq!(read.status, Status::Ok);
    }

    #[test]
    fn unpriced_traffic_warns_with_the_verb_that_names_it() {
        let clean = unpriced_verdict(&json!({"unpriced_calls": 0, "models": []}), None);
        assert_eq!(clean.status, Status::Ok);
        let body = json!({"unpriced_calls": 7, "models": [{}, {}]});
        let c = unpriced_verdict(&body, Some("p1"));
        assert_eq!(c.status, Status::Warn);
        assert!(c.detail.starts_with("7 recent calls across 2 models"));
        assert!(c
            .fix
            .as_deref()
            .is_some_and(|f| f.contains("lt prices unpriced --project p1")));
    }
}
