//! Webhook-secret rotation: `POST /v1/alert-channels/:id/rotate-secret`.
//!
//! A signing secret that can only ever be minted at create time is a secret that is never changed —
//! the receiver's config is the only other copy, and swapping it atomically with the sender is not
//! possible. So a rotation keeps the **previous** key signing alongside the new one for a declared
//! overlap: each delivery carries a `v1=` for both, a receiver on either secret verifies, and once
//! the overlap lapses the retired secret stops being accepted (see
//! [`AlertChannel::live_prev_secret`]).

use axum::{
    extract::{Path, State},
    http::HeaderMap,
    Json,
};
use lighttrack_core::time::{Duration, Timestamp};
use serde::Deserialize;
use serde_json::{json, Value};

use lighttrack_core::{new_id, ChannelKind};

use super::sign;
use crate::error::ApiError;
use crate::guards::{authenticate, ensure_can_admin};
use crate::state::{spawn_db, AppState};

/// How long the previous secret keeps signing when the caller does not say.
const DEFAULT_OVERLAP_SECS: i64 = 24 * 3600;
/// The longest overlap a caller may declare. A "temporary" second key that lives for a year is a
/// second permanent key.
const MAX_OVERLAP_SECS: i64 = 30 * 24 * 3600;

/// A fresh plaintext secret. Shown once; only `sha256(secret)` is stored.
pub(super) fn mint_secret() -> String {
    format!("whsec_{}", new_id().replace('-', ""))
}

#[derive(Deserialize, Default)]
pub(crate) struct RotateReq {
    /// Seconds the previous secret keeps verifying. `0` retires it immediately.
    #[serde(default)]
    overlap_secs: Option<i64>,
}

fn overlap_until(req: &RotateReq, now: Timestamp) -> Result<Timestamp, ApiError> {
    let secs = req.overlap_secs.unwrap_or(DEFAULT_OVERLAP_SECS);
    if !(0..=MAX_OVERLAP_SECS).contains(&secs) {
        return Err(ApiError::bad_request(format!(
            "overlap_secs must be between 0 and {MAX_OVERLAP_SECS}"
        )));
    }
    Ok(now + Duration::seconds(secs))
}

pub(crate) async fn rotate_secret(
    State(st): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(req): Json<RotateReq>,
) -> Result<Json<Value>, ApiError> {
    let p = authenticate(&st, &headers).await?;
    ensure_can_admin(&p)?;
    let until = overlap_until(&req, Timestamp::now())?;
    let secret = mint_secret();
    let new_hash = sign::derive_key(&secret);

    let store = st.store.clone();
    let sc = p.scope_owned();
    let id2 = id.clone();
    let current = {
        let (store, sc, id2) = (store.clone(), sc.clone(), id.clone());
        spawn_db(move || store.get_alert_channel(sc.as_deref().into(), &id2)).await?
    }
    .ok_or_else(|| ApiError::not_found(format!("alert channel '{id}' not found")))?;
    // Rotating a non-webhook channel would mint a secret nothing ever signs with.
    if current.kind != ChannelKind::Webhook {
        return Err(ApiError::bad_request(format!(
            "only webhook channels are signed; '{id}' is a {} channel",
            current.kind.as_str()
        )));
    }
    let channel = spawn_db(move || {
        store.rotate_alert_channel_secret(sc.as_deref().into(), &id2, &new_hash, until)
    })
    .await?
    .ok_or_else(|| ApiError::not_found(format!("alert channel '{id}' not found")))?;

    let had_previous = channel.prev_secret_hash.is_some();
    let mut out = serde_json::to_value(channel.redacted())
        .map_err(|e| ApiError::internal(format!("alert channel is not serializable: {e}")))?;
    if let Some(obj) = out.as_object_mut() {
        obj.insert("secret".into(), json!(secret));
        obj.insert(
            "secret_note".into(),
            json!(
                "Shown once. Put it in your receiver now: until `prev_secret_expires_at` the \
                 previous secret still verifies, after that only this one does."
            ),
        );
        obj.insert("previous_secret_active".into(), json!(had_previous));
    }
    Ok(Json(out))
}

#[cfg(test)]
#[path = "rotation_tests.rs"]
mod tests;
