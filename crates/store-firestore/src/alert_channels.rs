//! `alert_channels` collection: create / get / list / delete.
//!
//! Same shape as SQLite and Postgres. A global channel is `project_id` absent — Firestore has no
//! `NULL` to filter on, so the row carries an explicit `global` boolean and the two listings query
//! that, which keeps "the project's own" and "the deployment's" genuinely disjoint.

use serde_json::json;

use lighttrack_core::{AlertChannel, ChannelKind, DecodedFilters};
use lighttrack_store::codec::{fmt_ts, parse_ts};
use lighttrack_store::{Result, StoreError};

use crate::codec::*;
use crate::rest::Rest;

const COLL: &str = "alert_channels";

fn channel_fields(c: &AlertChannel) -> Result<Fields> {
    let mut m = Fields::new();
    m.insert("id".into(), json!(c.id));
    m.insert("project_id".into(), json!(c.project_id));
    // Firestore cannot filter on "field is absent", so global-ness is a value, not an absence.
    m.insert("global".into(), json!(c.project_id.is_none()));
    m.insert("kind".into(), json!(c.kind.as_str()));
    m.insert("target".into(), json!(c.target));
    m.insert("secret_hash".into(), json!(c.secret_hash));
    m.insert("prev_secret_hash".into(), json!(c.prev_secret_hash));
    m.insert(
        "prev_secret_expires_at".into(),
        json!(c.prev_secret_expires_at.map(fmt_ts)),
    );
    m.insert("min_severity".into(), json!(c.min_severity.as_str()));
    m.insert("kinds".into(), json!(serde_json::to_string(&c.kinds)?));
    // `fbool` reads a stored integer 0/1 (see `datasets`/`labels`/`limits`/`margin_policies`/
    // `projects`), not a Firestore boolean value — a real `json!(c.enabled)` here round-trips
    // through the emulator as a `booleanValue` that `fbool`'s `fi64` never matches, so every channel
    // silently came back disabled.
    m.insert("enabled".into(), json!(c.enabled as i64));
    m.insert("created_at".into(), json!(fmt_ts(c.created_at)));
    Ok(m)
}

pub(crate) fn create_alert_channel(rest: &Rest, c: &AlertChannel) -> Result<()> {
    rest.put_doc(COLL, &c.id, &channel_fields(c)?)
}

/// One channel by id, in `project`'s scope. An operator scope (`None`) reads the project-less
/// channels it owns, mirroring the listing — the two reads must agree on what a scope can see.
pub(crate) fn get_alert_channel(
    rest: &Rest,
    project: Option<&str>,
    id: &str,
) -> Result<Option<AlertChannel>> {
    let c = rest
        .get_doc(COLL, id)?
        .as_ref()
        .map(channel_from)
        .transpose()?;
    Ok(c.filter(|c| c.project_id.as_deref() == project))
}

pub(crate) fn list_alert_channels(rest: &Rest, project: Option<&str>) -> Result<Vec<AlertChannel>> {
    let filters: Vec<(&str, &str, serde_json::Value)> = match project {
        Some(p) => vec![("project_id", "EQUAL", json!(p))],
        None => vec![("global", "EQUAL", json!(true))],
    };
    let docs = rest.query(COLL, &filters, None, None)?;
    docs.iter().map(channel_from).collect()
}

pub(crate) fn delete_alert_channel(rest: &Rest, project: Option<&str>, id: &str) -> Result<bool> {
    if get_alert_channel(rest, project, id)?.is_none() {
        return Ok(false);
    }
    rest.delete_doc(COLL, id)
}

/// Install `new_hash` as the signing key, demoting the current one to the previous key until
/// `prev_until`. Firestore REST offers no read-modify-write transaction here, so this is a read
/// followed by a field-masked PATCH: two *simultaneous* rotations of one channel can race (the
/// later write wins, and its "previous" key may be the earlier rotation's new key). Rotation is an
/// operator action, not a hot path, so that is declared rather than hidden.
pub(crate) fn rotate_alert_channel_secret(
    rest: &Rest,
    project: Option<&str>,
    id: &str,
    new_hash: &str,
    prev_until: lighttrack_core::time::Timestamp,
) -> Result<Option<AlertChannel>> {
    let Some(current) = get_alert_channel(rest, project, id)? else {
        return Ok(None);
    };
    let mut m = Fields::new();
    m.insert("secret_hash".into(), json!(new_hash));
    m.insert("prev_secret_hash".into(), json!(current.secret_hash));
    let expires = current.secret_hash.as_ref().map(|_| fmt_ts(prev_until));
    m.insert("prev_secret_expires_at".into(), json!(expires));
    rest.patch_fields(
        COLL,
        id,
        &m,
        &["secret_hash", "prev_secret_hash", "prev_secret_expires_at"],
    )?;
    get_alert_channel(rest, project, id)
}

fn channel_from(m: &Fields) -> Result<AlertChannel> {
    let id: String = freq(m, "id")?;
    let kind_raw = fstr(m, "kind").unwrap_or_default();
    let kind = ChannelKind::from_wire(&kind_raw).ok_or_else(|| {
        StoreError::Other(format!(
            "alert channel '{id}' carries an unknown kind '{kind_raw}'"
        ))
    })?;
    let created_at = fstr(m, "created_at").ok_or_else(|| missing("created_at"))?;
    let filters = DecodedFilters::decode(
        fstr(m, "min_severity").as_deref(),
        fstr(m, "kinds").as_deref(),
    );
    Ok(AlertChannel {
        id,
        project_id: fstr(m, "project_id"),
        kind,
        target: fstr(m, "target").unwrap_or_default(),
        secret_hash: fstr(m, "secret_hash"),
        prev_secret_hash: fstr(m, "prev_secret_hash"),
        prev_secret_expires_at: fstr(m, "prev_secret_expires_at")
            .as_deref()
            .map(parse_ts)
            .transpose()?,
        signed: None,
        // Fail-closed decode (see `DecodedFilters`): an unknown floor/kind never widens routing.
        min_severity: filters.min_severity,
        kinds: filters.kinds,
        enabled: fbool(m, "enabled") && !filters.degraded,
        created_at: parse_ts(&created_at)?,
    })
}
