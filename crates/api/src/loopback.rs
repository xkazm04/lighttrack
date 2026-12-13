//! The loopback first run: an unenforced instance may boot without the opt-out sentence only when
//! it binds a loopback address, and then it serves only requests whose `Host` names this machine.
//!
//! Why both halves. A loopback bind keeps the network out, which is the trade
//! `credential_boundary` asks an operator to name — the zero-config first run its doc promises.
//! It does not keep a browser out: any page the operator visits can make that browser call
//! `http://127.0.0.1:8787` after a DNS-rebinding swap, and the request then carries the
//! attacker's hostname in `Host`. Refusing every `Host` that is not a loopback name closes that
//! door without touching the token path. An operator who sets the opt-out sentence has accepted
//! network exposure (a proxy, a hostname), so the guard is installed only on the loopback route.

use std::net::{IpAddr, SocketAddr};

use axum::extract::Request;
use axum::http::{header::HOST, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

/// Whether `bind` (a `LIGHTTRACK_BIND` value) can only accept connections from this machine.
/// An unparseable or wildcard address is not loopback: when in doubt the boot gate stays shut.
pub(crate) fn is_loopback_bind(bind: &str) -> bool {
    if let Ok(addr) = bind.parse::<SocketAddr>() {
        return addr.ip().is_loopback();
    }
    matches!(bind.rsplit_once(':'), Some(("localhost", port)) if port.parse::<u16>().is_ok())
}

/// Whether a `Host` header value names this machine: `localhost`, `127.0.0.0/8` or `[::1]`, with
/// or without a port.
pub(crate) fn is_loopback_host(host: &str) -> bool {
    let host = host.trim();
    let name = if let Some(rest) = host.strip_prefix('[') {
        match rest.split_once(']') {
            Some((inner, _)) => inner,
            None => return false,
        }
    } else {
        host.rsplit_once(':').map_or(host, |(h, _)| h)
    };
    name.eq_ignore_ascii_case("localhost")
        || name
            .parse::<IpAddr>()
            .map(|ip| ip.is_loopback())
            .unwrap_or(false)
}

/// Middleware for the loopback route: a request naming any other host is refused before it can
/// reach a handler. A request with no `Host` at all (HTTP/1.0, a raw socket client) was not sent
/// by a browser, which always sends one, so it passes.
pub(crate) async fn require_loopback_host(req: Request, next: Next) -> Response {
    let host = req
        .headers()
        .get(HOST)
        .map(|h| h.to_str().unwrap_or("\u{fffd}").to_string());
    match host {
        Some(h) if !is_loopback_host(&h) => (
            StatusCode::FORBIDDEN,
            format!(
                "this LightTrack runs unauthenticated on loopback and serves only Host: localhost / \
                 127.0.0.1 / [::1], not {h:?}. To serve other hosts, set \
                 LIGHTTRACK_AUTH_MODE=enforced with LIGHTTRACK_ADMIN_KEY."
            ),
        )
            .into_response(),
        _ => next.run(req).await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_loopback_address_counts_as_a_loopback_bind() {
        for yes in [
            "127.0.0.1:8787",
            "127.0.0.2:1",
            "[::1]:8787",
            "localhost:8787",
        ] {
            assert!(is_loopback_bind(yes), "{yes}");
        }
        for no in [
            "0.0.0.0:8787",
            "[::]:8787",
            "192.168.1.4:8787",
            "example.com:80",
            "",
            "localhost",
        ] {
            assert!(!is_loopback_bind(no), "{no}");
        }
    }

    #[test]
    fn a_rebinding_hostname_is_not_a_loopback_host() {
        for yes in [
            "localhost",
            "localhost:8787",
            "LOCALHOST:1",
            "127.0.0.1:8787",
            "127.9.9.9",
            "[::1]:8787",
            "[::1]",
        ] {
            assert!(is_loopback_host(yes), "{yes}");
        }
        for no in [
            "evil.example:8787",
            "127.0.0.1.evil.example",
            "localhost.evil.example",
            "0.0.0.0:8787",
            "[::]:1",
            "[::1",
            "",
        ] {
            assert!(!is_loopback_host(no), "{no}");
        }
    }
}
