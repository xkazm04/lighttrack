//! `Surface::Outcomes`: outcome policies (track residue, M32) — what a project's signals mean.
//!
//! Append-only and versioned. There is no update statement in this file on purpose: a derived
//! label names the policy version that produced it, so a version that could be edited would
//! re-mean labels that were already counted into a kappa.

use rusqlite::{params, Connection, ErrorCode, OptionalExtension, Row};

use lighttrack_core::{OutcomePolicy, PolicyRule};

use crate::codec::{fmt_ts, parse_ts};
use crate::{Result, StoreError};

const COLS: &str = "project_id, name, version, rule, created_at";

/// A taken `(project, name, version)` is a [`StoreError::Conflict`], never an overwrite.
pub(super) fn put(conn: &Connection, p: &OutcomePolicy) -> Result<()> {
    conn.execute(
        &format!("INSERT INTO outcome_policies ({COLS}) VALUES (?1,?2,?3,?4,?5)"),
        params![
            p.project_id,
            p.name,
            p.version as i64,
            serde_json::to_string(&p.rule)?,
            fmt_ts(p.created_at),
        ],
    )
    .map_err(|e| match &e {
        rusqlite::Error::SqliteFailure(f, _) if f.code == ErrorCode::ConstraintViolation => {
            StoreError::Conflict(format!(
                "outcome policy '{}' v{} already exists",
                p.name, p.version
            ))
        }
        _ => e.into(),
    })?;
    Ok(())
}

/// One version; `None` is the newest.
pub(super) fn get(
    conn: &Connection,
    project: &str,
    name: &str,
    version: Option<u32>,
) -> Result<Option<OutcomePolicy>> {
    let raw = match version {
        Some(v) => conn
            .prepare(&format!(
                "SELECT {COLS} FROM outcome_policies \
                 WHERE project_id = ?1 AND name = ?2 AND version = ?3"
            ))?
            .query_row(params![project, name, v as i64], map_raw)
            .optional()?,
        None => conn
            .prepare(&format!(
                "SELECT {COLS} FROM outcome_policies WHERE project_id = ?1 AND name = ?2 \
                 ORDER BY version DESC LIMIT 1"
            ))?
            .query_row(params![project, name], map_raw)
            .optional()?,
    };
    raw.map(from_raw).transpose()
}

/// By name, newest version first within a name.
pub(super) fn list(conn: &Connection, project: Option<&str>) -> Result<Vec<OutcomePolicy>> {
    let order = "ORDER BY project_id, name, version DESC";
    let raws = match project {
        Some(p) => conn
            .prepare(&format!(
                "SELECT {COLS} FROM outcome_policies WHERE project_id = ?1 {order}"
            ))?
            .query_map(params![p], map_raw)?
            .collect::<rusqlite::Result<Vec<_>>>()?,
        None => conn
            .prepare(&format!("SELECT {COLS} FROM outcome_policies {order}"))?
            .query_map([], map_raw)?
            .collect::<rusqlite::Result<Vec<_>>>()?,
    };
    raws.into_iter().map(from_raw).collect()
}

type Raw = (String, String, i64, String, String);

fn map_raw(row: &Row) -> rusqlite::Result<Raw> {
    Ok((
        row.get(0)?,
        row.get(1)?,
        row.get(2)?,
        row.get(3)?,
        row.get(4)?,
    ))
}

fn from_raw(r: Raw) -> Result<OutcomePolicy> {
    Ok(OutcomePolicy {
        project_id: r.0,
        name: r.1,
        version: r.2.max(0) as u32,
        // A rule that no longer parses is an error, not an empty rule: an empty rule derives
        // "no signal" for every answer, which reads as coverage that was measured.
        rule: serde_json::from_str::<PolicyRule>(&r.3)?,
        created_at: parse_ts(&r.4)?,
    })
}
