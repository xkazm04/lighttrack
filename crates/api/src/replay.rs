//! The replay rule for client-keyed writes (`POST /v1/scores`, `POST /v1/labels` with an `id`,
//! `POST /v1/projects/:id/rubrics` by name): an **identical** replay answers 200 with the stored
//! record, a **conflicting** body under the same key answers 409. Stated once for clients in
//! `docs/API.md` ("Replays"), generated from the contract rows that carry `replay`.
//!
//! A harness that re-ships a run must be able to resend everything it sent: a 500 on the first
//! duplicate (what `scores` answered) stops the replay, and a store that mints a fresh id per
//! write (what `labels` did) turns every replay into a second copy of the ledger. Neither is
//! acceptable for a record somebody calibrates against.

use serde::Serialize;
use serde_json::Value;

use lighttrack_core::{Rubric, RubricDimension};
use lighttrack_store::StoreError;

use crate::error::ApiError;

/// Fields the server stamps when the client omits them. A replay that omits them again gets a
/// fresh stamp, so they are never part of "identical".
const SERVER_STAMPED: &[&str] = &["created_at"];

/// What a keyed insert found.
pub(crate) enum Write<T> {
    /// The key was free: the body is now the stored record.
    Inserted,
    /// The key was taken. `Some` is the stored record in the caller's scope; `None` is a key held
    /// somewhere the caller cannot see, which is a conflict whatever the body says.
    Taken(Option<T>),
}

/// Run `insert`; on a duplicate key, read the stored record with `get` (in the same blocking task,
/// so the answer is about the row that refused the write). Any other store error passes through.
pub(crate) fn insert_or_read<T>(
    insert: impl FnOnce() -> Result<(), StoreError>,
    get: impl FnOnce() -> Result<Option<T>, StoreError>,
) -> Result<Write<T>, StoreError> {
    match insert() {
        Ok(()) => Ok(Write::Inserted),
        Err(StoreError::Conflict(_)) => Ok(Write::Taken(get()?)),
        Err(e) => Err(e),
    }
}

/// Settle a keyed write into the response body: the sent record when it was inserted, the stored
/// one when the replay is identical, a 409 naming the key otherwise.
pub(crate) fn settle<T: Serialize>(
    what: &str,
    key: &str,
    sent: T,
    outcome: Write<T>,
) -> Result<T, ApiError> {
    match outcome {
        Write::Inserted => Ok(sent),
        Write::Taken(Some(stored)) if same(&sent, &stored) => Ok(stored),
        Write::Taken(_) => Err(ApiError::conflict(format!(
            "{what} '{key}' already exists with a different body; an identical replay is \
             answered with the stored record, a changed one needs a new id"
        ))),
    }
}

/// What a rubric create says the rubric IS — everything a replay must match. The judge context and
/// `hide_expected` are part of it: they change what the judge reads, so what a verdict means.
#[derive(Serialize)]
pub(crate) struct RubricDef<'a> {
    pub(crate) dimensions: &'a [RubricDimension],
    pub(crate) threshold: f64,
    pub(crate) context: Option<&'a str>,
    pub(crate) hide_expected: bool,
}

/// A rubric is keyed by its **name** within a project: a setup script re-run must not mint a
/// second "safety" rubric beside the first. The newest generation of that name decides — the same
/// definition answers it (200, the stored rubric); anything else is a 409 that names the explicit
/// path to change a rubric, `POST /v1/rubrics/:id/versions`. Changing a rubric in place would
/// rewrite what its stored verdicts claim to have measured.
pub(crate) fn rubric_by_name(
    existing: Vec<Rubric>,
    name: &str,
    sent: RubricDef<'_>,
) -> Result<Option<Rubric>, ApiError> {
    let Some(newest) = existing
        .into_iter()
        .filter(|r| r.name == name)
        .max_by_key(|r| (r.version, r.created_at))
    else {
        return Ok(None);
    };
    let stored = RubricDef {
        dimensions: &newest.dimensions,
        threshold: newest.threshold,
        context: newest.context.as_deref(),
        hide_expected: newest.hide_expected,
    };
    if same(&sent, &stored) {
        return Ok(Some(newest));
    }
    Err(ApiError::conflict(format!(
        "rubric '{name}' already exists in this project (id {}, version {}) with a different \
         definition; POST /v1/rubrics/{}/versions to change it",
        newest.id, newest.version, newest.id
    )))
}

/// The longest client-supplied id accepted — long enough for a UUID or a composed
/// `<run>:<call>:<turn>` key, short enough that an id is never a payload.
pub(crate) const MAX_CLIENT_ID: usize = 200;

/// A client id is one non-blank token of bounded length.
pub(crate) fn client_id(id: String) -> Result<String, ApiError> {
    let id = id.trim().to_string();
    if id.is_empty() || id.len() > MAX_CLIENT_ID || id.chars().any(char::is_whitespace) {
        return Err(ApiError::bad_request(format!(
            "id must be one non-blank token of at most {MAX_CLIENT_ID} bytes"
        )));
    }
    Ok(id)
}

/// Equal as JSON once the server-stamped fields are set aside.
pub(crate) fn same<T: Serialize>(a: &T, b: &T) -> bool {
    match (comparable(a), comparable(b)) {
        (Some(a), Some(b)) => a == b,
        _ => false,
    }
}

fn comparable<T: Serialize>(v: &T) -> Option<Value> {
    let mut v = serde_json::to_value(v).ok()?;
    if let Some(m) = v.as_object_mut() {
        for k in SERVER_STAMPED {
            m.remove(*k);
        }
    }
    Some(v)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::ErrorCode;
    use serde_json::json;

    #[test]
    fn identical_up_to_the_server_stamp_is_the_stored_record_and_anything_else_is_409() {
        let sent = json!({"id": "a", "value": 1, "created_at": "2026-12-10T00:00:00Z"});
        let stored = json!({"id": "a", "value": 1, "created_at": "2026-01-01T00:00:00Z"});
        let got = settle(
            "score",
            "a",
            sent.clone(),
            Write::Taken(Some(stored.clone())),
        )
        .unwrap_or_else(|_| panic!("an identical replay is not a conflict"));
        assert_eq!(
            got, stored,
            "the stored record, stamp and all, answers a replay"
        );

        let changed = json!({"id": "a", "value": 2});
        let err = settle("score", "a", changed, Write::Taken(Some(stored))).err();
        assert_eq!(err.map(|e| e.code()), Some(ErrorCode::Conflict));

        let hidden = settle("score", "a", sent.clone(), Write::Taken(None)).err();
        assert_eq!(
            hidden.map(|e| e.code()),
            Some(ErrorCode::Conflict),
            "a key held out of scope"
        );

        let fresh = settle("score", "a", sent.clone(), Write::Inserted)
            .unwrap_or_else(|_| panic!("a fresh insert answers the body"));
        assert_eq!(fresh, sent);
    }

    #[test]
    fn only_a_duplicate_key_is_read_back() {
        let w = insert_or_read(|| Err(StoreError::Conflict("dup".into())), || Ok(Some(7))).unwrap();
        assert!(matches!(w, Write::Taken(Some(7))));
        let w = insert_or_read(
            || Ok(()),
            || -> Result<Option<i32>, _> { panic!("not read") },
        );
        assert!(matches!(w, Ok(Write::Inserted)));
        let e = insert_or_read(|| Err(StoreError::Other("x".into())), || Ok(Some(1)));
        assert!(matches!(e, Err(StoreError::Other(_))));
    }

    /// The judge context is part of what a rubric is: a re-create that changes only the context
    /// is a 409 like a changed dimension, and the same context is idempotent.
    #[test]
    fn a_changed_context_under_the_same_name_is_a_conflict() {
        let stored: Rubric = serde_json::from_value(json!({
            "name": "triage", "context": "sig-node: kubelet",
            "dimensions": [{ "key": "owner", "description": "d", "weight": 1.0 }]
        }))
        .unwrap();
        let def = |context| RubricDef {
            dimensions: &stored.dimensions,
            threshold: stored.threshold,
            context,
            hide_expected: stored.hide_expected,
        };
        let again = rubric_by_name(
            vec![stored.clone()],
            "triage",
            def(Some("sig-node: kubelet")),
        );
        let again = again.unwrap_or_else(|e| panic!("an identical replay is not a conflict: {e}"));
        assert_eq!(again.map(|r| r.id), Some(stored.id.clone()));
        for other in [Some("sig-api: apiserver"), None] {
            let err = rubric_by_name(vec![stored.clone()], "triage", def(other)).err();
            assert_eq!(
                err.map(|e| e.code()),
                Some(ErrorCode::Conflict),
                "{other:?}"
            );
        }
    }
}

#[cfg(test)]
#[path = "tests_replay.rs"]
mod tests_http;
