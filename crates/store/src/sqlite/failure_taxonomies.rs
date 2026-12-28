//! `Surface::FailureModes`: the versioned failure-mode lists (M34).
//!
//! The two statements that change a row both carry `status = 'draft'`: a frozen version is what
//! annotations are counted under, so nothing here can touch one.

use lighttrack_core::time::Timestamp;
use rusqlite::{params, Connection, ErrorCode, OptionalExtension, Row};

use lighttrack_core::{FailureTaxonomy, TaxonomyStatus};

use crate::codec::{fmt_ts, parse_enum, parse_ts};
use crate::{Result, StoreError};

const COLS: &str = "id, project_id, name, version, status, modes, traces_read, last_new_mode_at, \
     proposed_by, created_at, frozen_at, frozen_by";

/// A taken `(project, name, version)` is a [`StoreError::Conflict`], never an overwrite.
pub(super) fn insert(conn: &Connection, t: &FailureTaxonomy) -> Result<()> {
    conn.execute(
        &format!(
            "INSERT INTO failure_taxonomies ({COLS}) \
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12)"
        ),
        params![
            t.id,
            t.project_id,
            t.name,
            t.version as i64,
            t.status.as_str(),
            serde_json::to_string(&t.modes)?,
            t.traces_read as i64,
            t.last_new_mode_at.map(|n| n as i64),
            t.proposed_by,
            fmt_ts(t.created_at),
            t.frozen_at.map(fmt_ts),
            t.frozen_by,
        ],
    )
    .map_err(|e| match &e {
        rusqlite::Error::SqliteFailure(f, _) if f.code == ErrorCode::ConstraintViolation => {
            StoreError::Conflict(format!(
                "failure taxonomy '{}' v{} already exists",
                t.name, t.version
            ))
        }
        _ => e.into(),
    })?;
    Ok(())
}

pub(super) fn update_draft(conn: &Connection, t: &FailureTaxonomy) -> Result<bool> {
    let changed = conn.execute(
        "UPDATE failure_taxonomies SET modes = ?3, traces_read = ?4, last_new_mode_at = ?5, \
         proposed_by = ?6 WHERE id = ?1 AND project_id = ?2 AND status = 'draft'",
        params![
            t.id,
            t.project_id,
            serde_json::to_string(&t.modes)?,
            t.traces_read as i64,
            t.last_new_mode_at.map(|n| n as i64),
            t.proposed_by,
        ],
    )?;
    Ok(changed == 1)
}

pub(super) fn freeze(
    conn: &Connection,
    project: Option<&str>,
    id: &str,
    at: Timestamp,
    by: &str,
) -> Result<bool> {
    let changed = conn.execute(
        &format!(
            "UPDATE failure_taxonomies SET status = 'frozen', frozen_at = ?3, frozen_by = ?4 \
             WHERE id = ?1 AND status = 'draft'{}",
            super::scope_and(2)
        ),
        params![id, project, fmt_ts(at), by],
    )?;
    Ok(changed == 1)
}

pub(super) fn get(
    conn: &Connection,
    project: Option<&str>,
    id: &str,
) -> Result<Option<FailureTaxonomy>> {
    let raw = conn
        .query_row(
            &format!(
                "SELECT {COLS} FROM failure_taxonomies WHERE id = ?1{}",
                super::scope_and(2)
            ),
            params![id, project],
            map_raw,
        )
        .optional()?;
    raw.map(from_raw).transpose()
}

/// By name, newest version first within a name.
pub(super) fn list(
    conn: &Connection,
    project: Option<&str>,
    status: Option<TaxonomyStatus>,
) -> Result<Vec<FailureTaxonomy>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {COLS} FROM failure_taxonomies \
         WHERE (?1 IS NULL OR project_id = ?1) AND (?2 IS NULL OR status = ?2) \
         ORDER BY project_id, name, version DESC"
    ))?;
    let raws = stmt
        .query_map(
            params![project, status.map(TaxonomyStatus::as_str)],
            map_raw,
        )?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    raws.into_iter().map(from_raw).collect()
}

struct Raw {
    head: (String, String, String, i64, String, String),
    reading: (i64, Option<i64>, String),
    when: (String, Option<String>, Option<String>),
}

fn map_raw(r: &Row) -> rusqlite::Result<Raw> {
    Ok(Raw {
        head: (
            r.get(0)?,
            r.get(1)?,
            r.get(2)?,
            r.get(3)?,
            r.get(4)?,
            r.get(5)?,
        ),
        reading: (r.get(6)?, r.get(7)?, r.get(8)?),
        when: (r.get(9)?, r.get(10)?, r.get(11)?),
    })
}

fn from_raw(r: Raw) -> Result<FailureTaxonomy> {
    Ok(FailureTaxonomy {
        id: r.head.0,
        project_id: r.head.1,
        name: r.head.2,
        version: r.head.3.max(0) as u32,
        // Strict: a status this build cannot read must not become an editable draft.
        status: parse_enum("failure_taxonomies.status", &r.head.4)?,
        modes: serde_json::from_str(&r.head.5)?,
        traces_read: r.reading.0.max(0) as u32,
        last_new_mode_at: r.reading.1.map(|n| n.max(0) as u32),
        proposed_by: r.reading.2,
        created_at: parse_ts(&r.when.0)?,
        frozen_at: r.when.1.as_deref().map(parse_ts).transpose()?,
        frozen_by: r.when.2,
    })
}
