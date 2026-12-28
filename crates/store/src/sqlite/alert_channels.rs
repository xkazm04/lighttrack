//! Per-project alert routing: the `alert_channels` table.
//!
//! `project_id IS NULL` is a **global** channel — the shape the env-configured webhook/ntfy/email
//! destinations have always had. Those are synthesised at startup rather than written here, so
//! adding this table changes nothing for a deployment that has not created a channel.

use lighttrack_core::time::Timestamp;
use rusqlite::{params, Connection, OptionalExtension, Row};

use lighttrack_core::{AlertChannel, AlertKind, ChannelKind, DecodedFilters};

use crate::codec::{fmt_ts, parse_ts};
use crate::{Result, StoreError};

const COLS: &str = "id, project_id, kind, target, secret_hash, prev_secret_hash, min_severity, \
    kinds, enabled, created_at, prev_secret_expires_at";

pub(super) fn create(conn: &Connection, c: &AlertChannel) -> Result<()> {
    conn.execute(
        &format!("INSERT INTO alert_channels ({COLS}) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)"),
        params![
            c.id,
            c.project_id,
            c.kind.as_str(),
            c.target,
            c.secret_hash,
            c.prev_secret_hash,
            c.min_severity.as_str(),
            kinds_json(&c.kinds)?,
            c.enabled as i64,
            fmt_ts(c.created_at),
            c.prev_secret_expires_at.map(fmt_ts),
        ],
    )?;
    Ok(())
}

/// Install `new_hash` as the signing key, demoting the current one to the previous key until
/// `prev_until`. One UPDATE, so two concurrent rotations cannot both read the same "current" key.
/// An unsigned channel has nothing to overlap: it gains a key and no previous one.
pub(super) fn rotate_secret(
    conn: &Connection,
    project: Option<&str>,
    id: &str,
    new_hash: &str,
    prev_until: Timestamp,
) -> Result<Option<AlertChannel>> {
    let predicate = match project {
        Some(_) => "project_id = ?4",
        None => "project_id IS NULL",
    };
    let sql = format!(
        "UPDATE alert_channels SET prev_secret_hash = secret_hash, \
         prev_secret_expires_at = CASE WHEN secret_hash IS NULL THEN NULL ELSE ?3 END, \
         secret_hash = ?2 WHERE id = ?1 AND {predicate}"
    );
    let until = fmt_ts(prev_until);
    let n = match project {
        Some(p) => conn.execute(&sql, params![id, new_hash, until, p])?,
        None => conn.execute(&sql, params![id, new_hash, until])?,
    };
    if n == 0 {
        return Ok(None);
    }
    get(conn, project, id)
}

/// One channel by id, in `project`'s scope. An operator scope (`None`) reads the project-less
/// channels it owns, mirroring [`list`] — the two reads must agree on what a scope can see.
pub(super) fn get(
    conn: &Connection,
    project: Option<&str>,
    id: &str,
) -> Result<Option<AlertChannel>> {
    let predicate = match project {
        Some(_) => "project_id = ?2",
        None => "project_id IS NULL",
    };
    let sql = format!("SELECT {COLS} FROM alert_channels WHERE id = ?1 AND {predicate}");
    let mut stmt = conn.prepare(&sql)?;
    let raw = match project {
        Some(p) => stmt.query_row(params![id, p], map_raw).optional()?,
        None => stmt.query_row(params![id], map_raw).optional()?,
    };
    raw.map(from_raw).transpose()
}

/// One set or the other, never both: `Some(p)` is the project's own channels, `None` is the global
/// ones. Unioning them is [`Store::channels_for`](crate::Store::channels_for)'s job, which keeps the
/// "what did I configure for this project" read honest.
pub(super) fn list(conn: &Connection, project: Option<&str>) -> Result<Vec<AlertChannel>> {
    let predicate = match project {
        Some(_) => "project_id = ?1",
        None => "project_id IS NULL",
    };
    let sql = format!("SELECT {COLS} FROM alert_channels WHERE {predicate} ORDER BY created_at");
    let mut stmt = conn.prepare(&sql)?;
    let raws: rusqlite::Result<Vec<ChannelRaw>> = match project {
        Some(p) => stmt.query_map(params![p], map_raw)?.collect(),
        None => stmt.query_map([], map_raw)?.collect(),
    };
    raws.map_err(StoreError::from)?
        .into_iter()
        .map(from_raw)
        .collect()
}

pub(super) fn delete(conn: &Connection, project: Option<&str>, id: &str) -> Result<bool> {
    let n = match project {
        Some(p) => conn.execute(
            "DELETE FROM alert_channels WHERE id = ?1 AND project_id = ?2",
            params![id, p],
        )?,
        None => conn.execute(
            "DELETE FROM alert_channels WHERE id = ?1 AND project_id IS NULL",
            params![id],
        )?,
    };
    Ok(n > 0)
}

fn kinds_json(k: &[AlertKind]) -> Result<Option<String>> {
    if k.is_empty() {
        return Ok(None);
    }
    Ok(Some(serde_json::to_string(k)?))
}

type ChannelRaw = (
    String,
    Option<String>,
    String,
    String,
    Option<String>,
    Option<String>,
    String,
    Option<String>,
    i64,
    String,
    Option<String>,
);

fn map_raw(row: &Row) -> rusqlite::Result<ChannelRaw> {
    Ok((
        row.get(0)?,
        row.get(1)?,
        row.get(2)?,
        row.get(3)?,
        row.get(4)?,
        row.get(5)?,
        row.get(6)?,
        row.get(7)?,
        row.get(8)?,
        row.get(9)?,
        row.get(10)?,
    ))
}

fn from_raw(r: ChannelRaw) -> Result<AlertChannel> {
    let filters = DecodedFilters::decode(Some(&r.6), r.7.as_deref());
    Ok(AlertChannel {
        kind: ChannelKind::from_wire(&r.2).ok_or_else(|| {
            StoreError::Other(format!(
                "alert channel '{}' carries an unknown kind '{}'",
                r.0, r.2
            ))
        })?,
        id: r.0,
        project_id: r.1,
        target: r.3,
        secret_hash: r.4,
        prev_secret_hash: r.5,
        prev_secret_expires_at: r.10.as_deref().map(parse_ts).transpose()?,
        signed: None,
        // Fail-closed decode (see `DecodedFilters`): an unknown floor/kind never widens routing.
        min_severity: filters.min_severity,
        kinds: filters.kinds,
        enabled: r.8 != 0 && !filters.degraded,
        created_at: parse_ts(&r.9)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw_row(floor: &str, kinds: Option<&str>) -> Connection {
        let c = Connection::open_in_memory().expect("in-memory db");
        c.execute_batch(
            "CREATE TABLE alert_channels (id TEXT, project_id TEXT, kind TEXT, target TEXT, \
             secret_hash TEXT, prev_secret_hash TEXT, min_severity TEXT, kinds TEXT, \
             enabled INTEGER, created_at TEXT, prev_secret_expires_at TEXT);",
        )
        .expect("table");
        c.execute(
            &format!(
                "INSERT INTO alert_channels ({COLS}) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)"
            ),
            params![
                "c1",
                Option::<String>::None,
                "webhook",
                "https://x.test/h",
                Option::<String>::None,
                Option::<String>::None,
                floor,
                kinds,
                1i64,
                "2026-01-01T00:00:00.000000000Z",
                Option::<String>::None,
            ],
        )
        .expect("insert");
        c
    }

    /// A row a newer release wrote must narrow, never widen, who is paged.
    #[test]
    fn unknown_stored_filters_fail_closed() {
        let c = raw_row("urgent", Some(r#"["future_kind"]"#));
        let ch = get(&c, None, "c1").unwrap().expect("row");
        assert_eq!(ch.min_severity, lighttrack_core::Severity::Critical);
        assert!(!ch.enabled, "an all-unknown kind filter must match nothing");

        let ok = raw_row("warning", Some(r#"["score_drop","future_kind"]"#));
        let ch = get(&ok, None, "c1").unwrap().expect("row");
        assert_eq!(ch.kinds, vec![AlertKind::ScoreDrop]);
        assert!(ch.enabled);
    }
}
