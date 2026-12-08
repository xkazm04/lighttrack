//! One response layer that puts axum's extractor rejections inside the API error envelope.
//!
//! axum's `Json`/`Query`/`Path` extractors reject with a plain-text body (`text/plain`) and a
//! meaningful status — 400 malformed, 413 over the body limit, 415 wrong `Content-Type`, 422 valid
//! JSON of the wrong shape. 43 handlers use them, and none of them can answer in `{error:{code}}`,
//! so an SDK that parses the envelope choked on exactly the requests that were its own bug.
//!
//! Rather than touch every handler, the router carries this layer: any 400/413/415/422 whose body is
//! `text/plain` (which no handler in this crate produces on purpose — they all return [`ApiError`],
//! which is JSON) is rewritten into the envelope. The status is preserved; the framework's one-line
//! explanation becomes the `message`. The event doors keep their own `EnvelopeJson` extractor, whose
//! output is already JSON and passes through untouched.

use axum::body::{to_bytes, Body};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};

use crate::error::{ApiError, ErrorCode};

/// Rejection bodies are one short line; anything longer is not one and is left alone.
const MAX_REJECTION_BYTES: usize = 8 * 1024;

fn code_for(status: StatusCode) -> Option<ErrorCode> {
    match status {
        StatusCode::BAD_REQUEST => Some(ErrorCode::BadRequest),
        StatusCode::PAYLOAD_TOO_LARGE => Some(ErrorCode::PayloadTooLarge),
        StatusCode::UNSUPPORTED_MEDIA_TYPE => Some(ErrorCode::UnsupportedMediaType),
        StatusCode::UNPROCESSABLE_ENTITY => Some(ErrorCode::UnprocessableBody),
        _ => None,
    }
}

fn is_plain_text(resp: &Response) -> bool {
    resp.headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.starts_with("text/plain"))
}

/// `axum::middleware::map_response` target.
pub(crate) async fn envelope_rejections(resp: Response) -> Response {
    let Some(code) = code_for(resp.status()).filter(|_| is_plain_text(&resp)) else {
        return resp;
    };
    let (parts, body) = resp.into_parts();
    let message = match to_bytes(body, MAX_REJECTION_BYTES).await {
        Ok(b) => String::from_utf8_lossy(&b).trim().to_string(),
        // Too large or unreadable: not a one-line rejection, so do not pretend to know what it was.
        Err(_) => return Response::from_parts(parts, Body::empty()),
    };
    let message = if message.is_empty() {
        code.as_str().replace('_', " ")
    } else {
        message
    };
    ApiError::new(code, message).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::extract::DefaultBodyLimit;
    use axum::routing::post;
    use axum::{Json, Router};
    use serde::Deserialize;
    use serde_json::Value;
    use tower::ServiceExt;

    #[derive(Deserialize)]
    struct Body_ {
        #[allow(dead_code)]
        name: String,
    }

    async fn handler(Json(_): Json<Body_>) -> &'static str {
        "ok"
    }

    fn app() -> Router {
        Router::new()
            .route("/x", post(handler).layer(DefaultBodyLimit::max(64)))
            .layer(axum::middleware::map_response(envelope_rejections))
    }

    async fn send(content_type: Option<&str>, body: String) -> (StatusCode, Value) {
        let mut b = axum::http::Request::builder().method("POST").uri("/x");
        if let Some(ct) = content_type {
            b = b.header("content-type", ct);
        }
        let resp = app()
            .oneshot(b.body(Body::from(body)).unwrap())
            .await
            .unwrap();
        let status = resp.status();
        let bytes = to_bytes(resp.into_body(), usize::MAX).await.unwrap();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }

    fn assert_envelope(v: &Value, code: &str) {
        assert_eq!(v["error"]["code"], code, "{v}");
        assert!(
            !v["error"]["message"]
                .as_str()
                .unwrap_or_default()
                .is_empty(),
            "{v}"
        );
    }

    #[tokio::test]
    async fn malformed_json_is_a_400_bad_request_envelope() {
        let (s, v) = send(Some("application/json"), "{not json".into()).await;
        assert_eq!(s, StatusCode::BAD_REQUEST);
        assert_envelope(&v, "bad_request");
    }

    #[tokio::test]
    async fn json_of_the_wrong_shape_is_a_422_unprocessable_body_envelope() {
        let (s, v) = send(Some("application/json"), r#"{"nope":1}"#.into()).await;
        assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
        assert_envelope(&v, "unprocessable_body");
        assert!(
            v["error"]["message"].as_str().unwrap().contains("name"),
            "{v}"
        );
    }

    #[tokio::test]
    async fn a_missing_content_type_is_a_415_envelope() {
        let (s, v) = send(None, r#"{"name":"a"}"#.into()).await;
        assert_eq!(s, StatusCode::UNSUPPORTED_MEDIA_TYPE);
        assert_envelope(&v, "unsupported_media_type");
    }

    #[tokio::test]
    async fn an_oversized_body_is_a_413_envelope() {
        let big = format!(r#"{{"name":"{}"}}"#, "a".repeat(200));
        let (s, v) = send(Some("application/json"), big).await;
        assert_eq!(s, StatusCode::PAYLOAD_TOO_LARGE);
        assert_envelope(&v, "payload_too_large");
    }

    /// The layer is wired on the real router: a typed-`Json` route answers in the envelope.
    #[tokio::test]
    async fn the_wired_router_envelopes_a_real_routes_rejection() {
        let (state, _store) = crate::tests_ingest::setup(crate::redact::Redactor::off());
        let app = crate::build_router(state);
        let req = axum::http::Request::builder()
            .method("POST")
            .uri("/v1/projects")
            .header("content-type", "application/json")
            .body(Body::from("{broken"))
            .unwrap();
        let resp = app.oneshot(req).await.unwrap();
        assert!(resp.status().is_client_error());
        let bytes = to_bytes(resp.into_body(), usize::MAX).await.unwrap();
        let v: Value = serde_json::from_slice(&bytes).expect("body must be JSON");
        assert!(v["error"]["code"].is_string(), "{v}");
    }

    #[tokio::test]
    async fn a_good_request_and_an_existing_envelope_pass_through_untouched() {
        let (s, _) = send(Some("application/json"), r#"{"name":"a"}"#.into()).await;
        assert_eq!(s, StatusCode::OK);
        // An ApiError 400 is already JSON: it must not be re-wrapped.
        let resp = ApiError::bad_request("mine").into_response();
        let out = envelope_rejections(resp).await;
        let bytes = to_bytes(out.into_body(), usize::MAX).await.unwrap();
        let v: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(v["error"]["message"], "mine");
    }
}
