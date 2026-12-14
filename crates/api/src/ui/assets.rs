//! Static assets compiled into the binary, and the response headers every viewer response carries.
//! Asset URLs carry a content hash, so they are cached as immutable and a new build is never served
//! a stale stylesheet.

use std::sync::LazyLock;

use axum::body::Body;
use axum::extract::Path;
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use maud::Html;
use sha2::{Digest, Sha256};

/// One stylesheet served, several files authored: one per area of the page.
const CSS: &str = concat!(
    include_str!("assets/css/base.css"),
    include_str!("assets/css/chrome.css"),
    include_str!("assets/css/matrix.css"),
    include_str!("assets/css/judge.css"),
    include_str!("assets/css/drill.css"),
    include_str!("assets/css/states.css"),
    include_str!("assets/css/nav.css"),
    include_str!("assets/css/runs.css"),
    include_str!("assets/css/diff.css"),
    include_str!("assets/css/judgepage.css"),
);
const JS: &str = include_str!("assets/ui.js");
/// The head script that applies the remembered theme before first paint.
const THEME_JS: &str = include_str!("assets/theme.js");
const FAVICON: &str = include_str!("assets/favicon.svg");
/// htmx 2.0.11 (0BSD), vendored unmodified from the npm tarball — see `assets/vendor/`.
const HTMX: &str = include_str!("assets/vendor/htmx-2.0.11.min.js");
/// The same file gzipped, as shipped in the npm tarball (byte-identical once inflated): 17 KB on the
/// wire instead of 52 KB, with no compression dependency in the server.
const HTMX_GZ: &[u8] = include_bytes!("assets/vendor/htmx-2.0.11.min.js.gz");

static VERSION: LazyLock<String> = LazyLock::new(|| {
    let mut h = Sha256::new();
    for part in [CSS, JS, THEME_JS, FAVICON, HTMX] {
        h.update(part.as_bytes());
    }
    h.finalize()
        .iter()
        .take(5)
        .map(|b| format!("{b:02x}"))
        .collect()
});

pub(crate) fn href(name: &str) -> String {
    format!("/ui/assets/{name}?v={}", *VERSION)
}

/// No script but our own files, no inline style or script, nothing from another origin, no framing.
const CSP: &str = "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self' data:; \
                   connect-src 'self'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'";

fn harden(h: &mut HeaderMap) {
    h.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(CSP),
    );
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    h.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    h.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
}

/// A rendered page or fragment. Never cached: it is somebody's data, read with somebody's key.
pub(crate) fn html(status: StatusCode, body: Html) -> Response {
    let mut resp = (status, body.into_string()).into_response();
    let h = resp.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/html; charset=utf-8"),
    );
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    // The same URL answers a whole page or one fragment, depending on who asked.
    h.insert(
        header::VARY,
        HeaderValue::from_static("HX-Request, HX-Target, Authorization"),
    );
    harden(h);
    resp
}

fn accepts_gzip(h: &HeaderMap) -> bool {
    h.get(header::ACCEPT_ENCODING)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.split(',').any(|e| e.trim().starts_with("gzip")))
}

pub(crate) async fn serve(Path(name): Path<String>, req: HeaderMap) -> Response {
    let gz = name == "htmx.min.js" && accepts_gzip(&req);
    let (body, ctype) = match name.as_str() {
        "ui.css" => (CSS, "text/css; charset=utf-8"),
        "ui.js" => (JS, "text/javascript; charset=utf-8"),
        "theme.js" => (THEME_JS, "text/javascript; charset=utf-8"),
        "htmx.min.js" => (HTMX, "text/javascript; charset=utf-8"),
        "favicon.svg" => (FAVICON, "image/svg+xml"),
        _ => return (StatusCode::NOT_FOUND, "no such asset").into_response(),
    };
    let mut resp = if gz {
        Response::new(Body::from(HTMX_GZ))
    } else {
        Response::new(Body::from(body))
    };
    let h = resp.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static(ctype));
    if name == "htmx.min.js" {
        h.insert(header::VARY, HeaderValue::from_static("Accept-Encoding"));
    }
    if gz {
        h.insert(header::CONTENT_ENCODING, HeaderValue::from_static("gzip"));
    }
    h.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("public, max-age=31536000, immutable"),
    );
    harden(h);
    resp
}
