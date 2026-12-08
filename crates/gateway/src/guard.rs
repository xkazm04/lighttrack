//! The loopback boundary, enforced rather than assumed.
//!
//! The gateway has no auth of its own: its only protection is that nothing but this machine can
//! reach it. A browser breaks that quietly. A page on any site can make the browser send requests
//! to `127.0.0.1` (cross-origin `fetch`), and DNS rebinding makes a hostile name resolve to
//! loopback so the page reads responses too. Two checks close both: the `Host` header must name a
//! loopback host on the port actually bound (a rebound hostname fails here), and an `Origin`
//! header — which only browsers send — must itself be a loopback origin. A bind off loopback is
//! refused at startup unless explicitly opted into.

use std::net::{IpAddr, SocketAddr, ToSocketAddrs};

use axum::extract::{Request, State};
use axum::http::{header, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::json;

/// Opt-in for a non-loopback bind (e.g. a container that must listen on `0.0.0.0`).
pub const ALLOW_NONLOOPBACK_ENV: &str = "LIGHTTRACK_GATEWAY_ALLOW_NONLOOPBACK";

#[derive(Debug, Clone, Copy)]
pub struct Guard {
    /// The port the listener is actually bound to.
    pub port: u16,
    /// Set only by the non-loopback opt-in: the Host check cannot name every address then.
    pub any_host: bool,
}

fn is_loopback_name(host: &str) -> bool {
    let h = host.trim_matches(|c| c == '[' || c == ']');
    if h.eq_ignore_ascii_case("localhost") {
        return true;
    }
    h.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

/// Split `host[:port]`, bracket-aware for IPv6. `None` port means the header carried none.
fn split_host_port(authority: &str) -> (&str, Option<&str>) {
    if let Some(rest) = authority.strip_prefix('[') {
        return match rest.split_once(']') {
            Some((h, tail)) => (h, tail.strip_prefix(':')),
            None => (authority, None),
        };
    }
    match authority.rsplit_once(':') {
        Some((h, p)) => (h, Some(p)),
        None => (authority, None),
    }
}

fn host_allowed(value: &str, guard: &Guard) -> bool {
    let (host, port) = split_host_port(value.trim());
    if guard.any_host {
        return true;
    }
    // An absent port means the scheme default; the gateway is plain http.
    let port: u16 = match port {
        Some(p) => match p.parse() {
            Ok(p) => p,
            Err(_) => return false,
        },
        None => 80,
    };
    is_loopback_name(host) && port == guard.port
}

/// A browser's `Origin` is `scheme://host[:port]` (or the literal `null`). A loopback origin is a
/// local app of the user's own; anything else is a cross-site page.
fn origin_allowed(value: &str) -> bool {
    let Some((scheme, rest)) = value.trim().split_once("://") else {
        return false;
    };
    if scheme != "http" && scheme != "https" {
        return false;
    }
    let (host, _) = split_host_port(rest.trim_end_matches('/'));
    is_loopback_name(host)
}

pub async fn middleware(State(guard): State<Guard>, req: Request, next: Next) -> Response {
    let headers = req.headers();
    // A missing Host is an HTTP/1.0 client, not a browser: browsers and rebinding pages always
    // send one, so absence cannot be the attack and is let through.
    if let Some(host) = headers.get(header::HOST) {
        if !host.to_str().is_ok_and(|h| host_allowed(h, &guard)) {
            return refuse("Host header is not a loopback name on the bound port");
        }
    }
    if let Some(origin) = headers.get(header::ORIGIN) {
        if !origin.to_str().is_ok_and(origin_allowed) {
            return refuse("cross-site Origin refused: the gateway only serves loopback pages");
        }
    }
    next.run(req).await
}

fn refuse(message: &str) -> Response {
    (
        StatusCode::FORBIDDEN,
        Json(json!({ "error": { "message": message, "type": "forbidden", "code": "loopback_only" } })),
    )
        .into_response()
}

/// What startup decided about the bind address.
#[derive(Debug, PartialEq, Eq)]
pub enum BindVerdict {
    Loopback,
    /// Non-loopback, opted in: the caller must warn.
    OptedIn,
}

/// Refuse a bind that is not loopback unless `allow` (the env opt-in) is set. Names are resolved
/// because `localhost:8790` is loopback and `myhost:8790` is not; every address must qualify.
pub fn check_bind(bind: &str, allow: bool) -> Result<BindVerdict, String> {
    let addrs: Vec<SocketAddr> = bind
        .to_socket_addrs()
        .map_err(|e| format!("cannot resolve bind address '{bind}': {e}"))?
        .collect();
    if !addrs.is_empty() && addrs.iter().all(|a| a.ip().is_loopback()) {
        return Ok(BindVerdict::Loopback);
    }
    if allow {
        return Ok(BindVerdict::OptedIn);
    }
    Err(format!(
        "refusing to bind '{bind}': it is not a loopback address and the gateway has no auth of \
         its own. Bind 127.0.0.1, or set {ALLOW_NONLOOPBACK_ENV}=1 if an external authentication \
         layer fronts it (see docs/GATEWAY.md)"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    const G: Guard = Guard {
        port: 8790,
        any_host: false,
    };

    #[test]
    fn host_must_be_loopback_on_the_bound_port() {
        for ok in [
            "127.0.0.1:8790",
            "localhost:8790",
            "LOCALHOST:8790",
            "[::1]:8790",
        ] {
            assert!(host_allowed(ok, &G), "{ok}");
        }
        for bad in [
            "evil.example:8790",
            "127.0.0.1.evil.example:8790",
            "127.0.0.1:9999",
            "localhost",
            "192.168.1.5:8790",
            "127.0.0.1:x",
        ] {
            assert!(!host_allowed(bad, &G), "{bad}");
        }
    }

    #[test]
    fn origin_must_be_a_loopback_page() {
        assert!(origin_allowed("http://localhost:3000"));
        assert!(origin_allowed("http://127.0.0.1:8790"));
        for bad in [
            "null",
            "https://evil.example",
            "http://127.0.0.1.evil.example",
            "file://x",
        ] {
            assert!(!origin_allowed(bad), "{bad}");
        }
    }

    #[test]
    fn bind_refuses_off_loopback_without_the_opt_in() {
        assert_eq!(
            check_bind("127.0.0.1:8790", false),
            Ok(BindVerdict::Loopback)
        );
        assert_eq!(check_bind("[::1]:8790", false), Ok(BindVerdict::Loopback));
        assert!(check_bind("0.0.0.0:8790", false).is_err());
        assert_eq!(check_bind("0.0.0.0:8790", true), Ok(BindVerdict::OptedIn));
    }
}

#[cfg(test)]
mod http_tests {
    use super::*;
    use axum::body::Body;
    use axum::http::Request;
    use axum::routing::{get, post};
    use axum::Router;
    use tower::ServiceExt;

    fn app() -> Router {
        Router::new()
            .route("/health", get(|| async { "ok" }))
            .route("/v1/chat/completions", post(|| async { "ok" }))
            .layer(axum::middleware::from_fn_with_state(
                Guard {
                    port: 8790,
                    any_host: false,
                },
                middleware,
            ))
    }

    async fn status(method: &str, uri: &str, headers: &[(&str, &str)]) -> StatusCode {
        let mut req = Request::builder().method(method).uri(uri);
        for (k, v) in headers {
            req = req.header(*k, *v);
        }
        app()
            .oneshot(req.body(Body::empty()).unwrap())
            .await
            .unwrap()
            .status()
    }

    #[tokio::test]
    async fn a_rebinding_host_is_refused_on_every_route() {
        let rebound = [("host", "attacker.example:8790")];
        assert_eq!(
            status("GET", "/health", &rebound).await,
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            status("POST", "/v1/chat/completions", &rebound).await,
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            status("GET", "/health", &[("host", "127.0.0.1:8790")]).await,
            StatusCode::OK
        );
    }

    #[tokio::test]
    async fn a_cross_site_origin_is_refused_on_every_route() {
        let ok_host = ("host", "127.0.0.1:8790");
        for origin in ["https://evil.example", "null"] {
            for (m, p) in [("GET", "/health"), ("POST", "/v1/chat/completions")] {
                assert_eq!(
                    status(m, p, &[ok_host, ("origin", origin)]).await,
                    StatusCode::FORBIDDEN,
                    "{m} {p} {origin}"
                );
            }
        }
        // No Origin (an SDK) and a loopback Origin (the user's own local app) pass.
        assert_eq!(status("GET", "/health", &[ok_host]).await, StatusCode::OK);
        assert_eq!(
            status(
                "GET",
                "/health",
                &[ok_host, ("origin", "http://localhost:3000")]
            )
            .await,
            StatusCode::OK
        );
    }
}
