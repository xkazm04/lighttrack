//! An event as the client sent it: the parsed [`LlmEvent`] plus the one fact the struct cannot hold —
//! whether the client supplied `ts` at all.
//!
//! `ts` defaults to the server's clock when absent, so after deserialization a defaulted `ts` and a
//! client-chosen one look identical. The replay test (`same_logical_event`) must compare only what the
//! client actually said: otherwise an emitter that sends an `id` but no `ts` has its retry refused with
//! a 409, because the retry was stamped a few seconds later than the original. The flag is read from
//! the raw JSON, so the wire format is unchanged.

use axum::{
    body::Bytes,
    extract::{FromRequest, Request},
    response::{IntoResponse, Response},
};
use serde_json::Value;

use lighttrack_core::LlmEvent;

use crate::error::ApiError;

pub(crate) struct Candidate {
    pub(crate) ev: LlmEvent,
    pub(crate) ts_supplied: bool,
}

/// Why one item could not be parsed: its id when it had a readable one, and a client-safe reason.
pub(crate) struct ParseFailure {
    pub(crate) id: Option<String>,
    pub(crate) reason: String,
}

impl Candidate {
    pub(crate) fn from_value(v: Value) -> Result<Candidate, ParseFailure> {
        let ts_supplied = v.get("ts").is_some_and(|t| !t.is_null());
        let id = v
            .get("id")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .map(str::to_string);
        // `usage` defaults to zeros when absent, so the struct cannot say "never counted"; the raw
        // body can. Recorded as the marker `prepare_event` canonicalizes.
        let absent = lighttrack_core::usage_marker::absent_in_wire(&v);
        match serde_json::from_value::<LlmEvent>(v) {
            Ok(mut ev) => {
                lighttrack_core::usage_marker::merge(&mut ev, &absent);
                Ok(Candidate { ev, ts_supplied })
            }
            Err(e) => Err(ParseFailure {
                id,
                reason: format!("not a valid event: {e}"),
            }),
        }
    }
}

/// A JSON body extractor whose failures answer in the API error envelope. axum's own `Json`
/// rejection is plain text outside the envelope, so an SDK parsing `{error:{code}}` choked on it.
/// Yields the raw `Value` so the caller can parse items individually.
pub(crate) struct EnvelopeJson(pub(crate) Value);

impl<S: Send + Sync> FromRequest<S> for EnvelopeJson {
    type Rejection = Response;

    async fn from_request(req: Request, state: &S) -> Result<Self, Self::Rejection> {
        // Body-limit failures keep axum's 413; only a syntactically bad body is ours to reword.
        let bytes = Bytes::from_request(req, state)
            .await
            .map_err(IntoResponse::into_response)?;
        serde_json::from_slice::<Value>(&bytes)
            .map(EnvelopeJson)
            .map_err(|e| {
                ApiError::bad_request(format!("request body is not valid JSON: {e}"))
                    .into_response()
            })
    }
}
