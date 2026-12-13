//! The demo's own API client: many requests in one command, each answered as `(status, body)` so
//! the flow can treat a 409 as "already there" instead of exiting the way `http::call` does.

use anyhow::{bail, Context, Result};
use reqwest::Method;
use serde_json::Value;

use crate::cli::Cli;
use crate::http::{client, error_line, url};

pub(crate) struct Api<'a> {
    cli: &'a Cli,
    http: reqwest::blocking::Client,
}

impl<'a> Api<'a> {
    pub(crate) fn new(cli: &'a Cli) -> Self {
        Api {
            cli,
            http: client(),
        }
    }

    pub(crate) fn base(&self) -> &str {
        &self.cli.base
    }

    pub(crate) fn send(
        &self,
        method: Method,
        path: &str,
        body: Option<&Value>,
    ) -> Result<(u16, Value)> {
        let mut req = self.http.request(method.clone(), url(&self.cli.base, path));
        if let Some(k) = &self.cli.key {
            req = req.bearer_auth(k);
        }
        if let Some(b) = body {
            req = req.json(b);
        }
        let resp = req
            .send()
            .with_context(|| format!("{method} {path}: could not reach {}", self.cli.base))?;
        let status = resp.status().as_u16();
        let text = resp.text()?;
        let v = serde_json::from_str(&text).unwrap_or(Value::String(text));
        Ok((status, v))
    }

    /// A request that must succeed; a refusal becomes an error naming the call and the API's reason.
    pub(crate) fn ok(&self, method: Method, path: &str, body: Option<&Value>) -> Result<Value> {
        let (status, v) = self.send(method.clone(), path, body)?;
        if (200..300).contains(&status) {
            return Ok(v);
        }
        bail!("{method} {path} answered HTTP {status}: {}", reason(&v))
    }

    pub(crate) fn get(&self, path: &str) -> Result<Value> {
        self.ok(Method::GET, path, None)
    }

    pub(crate) fn post(&self, path: &str, body: &Value) -> Result<Value> {
        self.ok(Method::POST, path, Some(body))
    }
}

/// The API's `code: message` line, or the body as text.
pub(crate) fn reason(v: &Value) -> String {
    let text = match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    };
    error_line(&text).unwrap_or(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refusal_reads_as_code_and_message() {
        let v: Value = serde_json::json!({"error": {"code": "conflict", "message": "exists"}});
        assert_eq!(reason(&v), "conflict: exists");
        assert_eq!(
            reason(&Value::String("502 Bad Gateway".into())),
            "502 Bad Gateway"
        );
    }
}
