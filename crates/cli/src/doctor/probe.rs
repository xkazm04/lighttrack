//! The small HTTP surface `init` and `doctor` share: a request that returns its status instead of
//! exiting (unlike `crate::http::call`), and the two facts no endpoint states outright — which auth
//! mode the API runs in, and which version it is.

use std::time::Duration;

use reqwest::Method;
use serde_json::Value;

use crate::http::url;

/// A diagnostic must come back quickly even from an address that accepts and then hangs; a refused
/// connection returns at once regardless.
const PROBE_TIMEOUT: Duration = Duration::from_secs(10);

/// What to do when the API cannot be reached at all. Shared so `init` and `doctor` say the same.
pub(crate) const DOWN_FIX: &str = "start the API: `lighttrack-api` (binds 127.0.0.1:8787; README \
     \"Install\" has the container and prebuilt binaries), or point lt at a running one with \
     `--base <url>` / LIGHTTRACK_URL";

pub(crate) struct Api {
    base: String,
    client: reqwest::blocking::Client,
}

pub(crate) struct Reply {
    pub(crate) status: u16,
    pub(crate) body: String,
}

impl Reply {
    pub(crate) fn success(&self) -> bool {
        (200..300).contains(&self.status)
    }

    pub(crate) fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap_or(Value::Null)
    }

    /// The API envelope's `error.code`, e.g. `conflict` or `key_expired`.
    pub(crate) fn code(&self) -> Option<String> {
        self.json()
            .pointer("/error/code")
            .and_then(Value::as_str)
            .map(str::to_string)
    }

    /// The envelope's `error.message`, else the raw body trimmed to something printable.
    pub(crate) fn message(&self) -> String {
        match self
            .json()
            .pointer("/error/message")
            .and_then(Value::as_str)
        {
            Some(m) => m.to_string(),
            None => self.body.trim().chars().take(200).collect(),
        }
    }
}

impl Api {
    pub(crate) fn new(base: &str) -> Self {
        let client = reqwest::blocking::Client::builder()
            .timeout(PROBE_TIMEOUT)
            .build()
            .unwrap_or_else(|_| reqwest::blocking::Client::new());
        Api {
            base: base.to_string(),
            client,
        }
    }

    pub(crate) fn base(&self) -> &str {
        &self.base
    }

    /// `Err` is a transport failure (refused, timed out, DNS) — the API was never heard from.
    pub(crate) fn send(
        &self,
        method: Method,
        path: &str,
        bearer: Option<&str>,
        body: Option<Value>,
    ) -> Result<Reply, String> {
        let mut req = self.client.request(method, url(&self.base, path));
        if let Some(k) = bearer {
            req = req.bearer_auth(k);
        }
        if let Some(b) = body {
            req = req.json(&b);
        }
        let resp = req.send().map_err(|e| transport_reason(&e))?;
        let status = resp.status().as_u16();
        let body = resp.text().map_err(|e| e.to_string())?;
        Ok(Reply { status, body })
    }

    pub(crate) fn get(&self, path: &str, bearer: Option<&str>) -> Result<Reply, String> {
        self.send(Method::GET, path, bearer, None)
    }
}

/// reqwest's top-level message is "error sending request for url (...)"; the useful part (refused,
/// timed out) is in the source chain.
fn transport_reason(e: &reqwest::Error) -> String {
    if e.is_timeout() {
        return format!("timed out after {}s", PROBE_TIMEOUT.as_secs());
    }
    let mut src: Option<&dyn std::error::Error> = std::error::Error::source(e);
    let mut last = e.to_string();
    while let Some(s) = src {
        last = s.to_string();
        src = s.source();
    }
    last
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum AuthMode {
    Dev,
    Enforced,
    /// The probe answered with something neither mode produces; the payload says what.
    Unknown(String),
}

/// The API does not publish its auth mode, so ask a read endpoint with **no** bearer token: dev mode
/// serves it as its admin-equivalent principal, enforced mode refuses it with a 401. One refused
/// probe is far below the failed-credential throttle.
pub(crate) fn auth_mode(api: &Api) -> AuthMode {
    match api.get("/v1/capabilities", None) {
        Ok(r) if r.success() => AuthMode::Dev,
        Ok(r) if r.status == 401 => AuthMode::Enforced,
        Ok(r) => AuthMode::Unknown(format!("GET /v1/capabilities answered HTTP {}", r.status)),
        Err(e) => AuthMode::Unknown(e),
    }
}

/// The API's own version, from `info.version` of its unauthenticated OpenAPI document.
pub(crate) fn api_version(api: &Api) -> Option<String> {
    let r = api.get("/openapi.json", None).ok().filter(Reply::success)?;
    r.json()
        .pointer("/info/version")
        .and_then(Value::as_str)
        .map(str::to_string)
}

/// This `lt`'s version; the workspace versions every binary together.
pub(crate) const LT_VERSION: &str = env!("CARGO_PKG_VERSION");

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_error_envelope_yields_its_code_and_message() {
        let r = Reply {
            status: 409,
            body: r#"{"error":{"code":"conflict","message":"project 'x' already exists"}}"#.into(),
        };
        assert_eq!(r.code().as_deref(), Some("conflict"));
        assert_eq!(r.message(), "project 'x' already exists");
        assert!(!r.success());
    }

    #[test]
    fn a_non_envelope_body_is_its_own_message() {
        let r = Reply {
            status: 502,
            body: "  bad gateway \n".into(),
        };
        assert_eq!(r.code(), None);
        assert_eq!(r.message(), "bad gateway");
    }
}
