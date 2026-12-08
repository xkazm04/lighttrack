//! Detecting the shared-bucket misconfiguration: forwarded headers arriving while no proxy is trusted.
//!
//! With `LIGHTTRACK_AUTH_TRUSTED_PROXY_HOPS=0` the throttle keys on the socket peer. Behind a reverse
//! proxy or Cloud Run that peer is the proxy for *every* client, so ten bad guesses from one caller
//! lock all of them out. The fix is not to trust `X-Forwarded-For` by default — a client could then
//! pick its own bucket — but to make the deployment say so loudly: a forwarded header on a request
//! that reached a hops=0 instance is direct evidence a proxy is in front of it.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use axum::http::HeaderMap;

/// Env vars platforms set on a container that is always fronted by their proxy.
const PROXIED_PLATFORM_VARS: &[&str] =
    &["K_SERVICE", "AWS_LAMBDA_FUNCTION_NAME", "WEBSITE_SITE_NAME"];

#[derive(Default)]
pub(crate) struct ProxyWatch {
    seen: AtomicU64,
    warned: AtomicBool,
}

pub(crate) fn has_forwarded_headers(headers: &HeaderMap) -> bool {
    headers.contains_key("x-forwarded-for") || headers.contains_key("forwarded")
}

impl ProxyWatch {
    /// A request carried forwarded headers while `trusted_hops == 0`. Counts, and logs once at error
    /// level — the log line is the operator's signal, the counter is what `/health` reports.
    pub(super) fn note_forwarded(&self) {
        self.seen.fetch_add(1, Ordering::Relaxed);
        if !self.warned.swap(true, Ordering::Relaxed) {
            tracing::error!(
                "requests carry X-Forwarded-For / Forwarded but LIGHTTRACK_AUTH_TRUSTED_PROXY_HOPS=0: \
                 behind a proxy every client shares the proxy's failed-auth bucket, so 10 bad guesses \
                 from anyone lock out everyone. Set LIGHTTRACK_AUTH_TRUSTED_PROXY_HOPS to the number \
                 of trusted proxies in front of this instance (see docs/PACKAGING.md)"
            );
        }
    }

    pub(crate) fn forwarded_seen(&self) -> u64 {
        self.seen.load(Ordering::Relaxed)
    }
}

/// Boot-time hint: a platform that always proxies is detected from its environment, so the warning
/// does not have to wait for the first request. `None` when nothing indicates a proxy.
pub(crate) fn platform_proxy_hint(is_set: impl Fn(&str) -> bool) -> Option<&'static str> {
    PROXIED_PLATFORM_VARS.iter().copied().find(|v| is_set(v))
}

pub(super) fn warn_at_boot(trusted_hops: usize) {
    if trusted_hops > 0 {
        return;
    }
    if let Some(var) = platform_proxy_hint(|v| std::env::var_os(v).is_some()) {
        tracing::error!(
            platform_var = var,
            "this looks like a proxied platform but LIGHTTRACK_AUTH_TRUSTED_PROXY_HOPS=0: all clients \
             will share one failed-auth bucket. Set it to the number of trusted proxies (Cloud Run: 1)"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forwarded_headers_are_counted_and_detected() {
        let mut h = HeaderMap::new();
        assert!(!has_forwarded_headers(&h));
        h.insert("x-forwarded-for", "1.2.3.4".parse().unwrap());
        assert!(has_forwarded_headers(&h));
        let w = ProxyWatch::default();
        w.note_forwarded();
        w.note_forwarded();
        assert_eq!(w.forwarded_seen(), 2);
    }

    #[test]
    fn a_proxied_platform_is_recognised_from_its_environment() {
        assert_eq!(platform_proxy_hint(|v| v == "K_SERVICE"), Some("K_SERVICE"));
        assert_eq!(platform_proxy_hint(|_| false), None);
    }
}
