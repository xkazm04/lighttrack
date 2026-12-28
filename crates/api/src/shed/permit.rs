//! The ingest permit as something the store work can hold.
//!
//! `ingest_admission` bounds how many ingest requests may be in flight, but a deadline cuts the HTTP
//! *wait*, not the `spawn_blocking` store write behind it: dropping the handler future leaves that
//! write running (and, on Postgres, holding the project's advisory lock). If the permit were released
//! at the deadline, a saturated backend would be handed fresh requests on top of the writes it had not
//! finished, and occupancy would exceed the configured cap exactly when the backend is slowest.
//!
//! So the permit travels in a request extension, shared by `Arc`. The middleware keeps one handle and
//! each blocking store closure takes another; the permit returns to the semaphore only when the last
//! handle drops, i.e. when the store work has actually ended.

use std::convert::Infallible;
use std::sync::Arc;

use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use tokio::sync::OwnedSemaphorePermit;

/// A shared, possibly empty (shedding disabled, or a router built without the layer) permit handle.
#[derive(Clone, Default)]
pub(crate) struct IngestPermit {
    // Never read: holding it is the point; its Drop returns the slot.
    _held: Option<Arc<OwnedSemaphorePermit>>,
}

impl IngestPermit {
    pub(super) fn new(permit: Option<OwnedSemaphorePermit>) -> Self {
        IngestPermit {
            _held: permit.map(Arc::new),
        }
    }
}

impl<S: Send + Sync> FromRequestParts<S> for IngestPermit {
    type Rejection = Infallible;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Infallible> {
        Ok(parts
            .extensions
            .get::<IngestPermit>()
            .cloned()
            .unwrap_or_default())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::Duration;

    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use axum::{routing::post, Router};
    use tower::ServiceExt;

    use super::IngestPermit;
    use crate::redact::Redactor;
    use crate::shed::{ingest_admission, IngestGuard};
    use crate::state::spawn_db_held;
    use crate::tests_ingest::setup;

    /// A handler whose store work (a slow blocking call) outlives the request deadline.
    async fn slow_write(held: IngestPermit) -> StatusCode {
        let _ = spawn_db_held(held, || {
            std::thread::sleep(Duration::from_millis(400));
            Ok(())
        })
        .await;
        StatusCode::OK
    }

    fn req() -> Request<Body> {
        Request::builder()
            .method("POST")
            .uri("/w")
            .body(Body::empty())
            .unwrap()
    }

    /// After the deadline cuts a request whose write is still running, the slot is still taken: a new
    /// request is shed (503), not admitted on top of the unfinished write. Once the write ends the
    /// slot is free again.
    #[tokio::test]
    async fn a_timed_out_request_keeps_its_slot_until_the_write_ends() {
        let (mut st, _store) = setup(Redactor::off());
        st.ingest_guard = Arc::new(IngestGuard::with_limits(1, Some(Duration::from_millis(50))));
        let guard = st.ingest_guard.clone();
        let app = Router::new()
            .route(
                "/w",
                post(slow_write).layer(axum::middleware::from_fn_with_state(
                    st.clone(),
                    ingest_admission,
                )),
            )
            .with_state(st);

        let first = app.clone().oneshot(req()).await.unwrap();
        assert_eq!(first.status(), StatusCode::GATEWAY_TIMEOUT);
        assert_eq!(
            guard.in_flight(),
            1,
            "the abandoned write still holds the slot"
        );

        let second = app.clone().oneshot(req()).await.unwrap();
        assert_eq!(
            second.status(),
            StatusCode::SERVICE_UNAVAILABLE,
            "no admission beyond the cap while the slow write runs"
        );

        // Polled, not one fixed sleep: on a busy machine the write ends late and still releases it.
        for _ in 0..200 {
            if guard.in_flight() == 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert_eq!(guard.in_flight(), 0, "released when the store work ended");
        let third = app.clone().oneshot(req()).await.unwrap();
        assert_ne!(third.status(), StatusCode::SERVICE_UNAVAILABLE);
    }
}
