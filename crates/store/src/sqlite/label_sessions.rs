//! `Surface::LabelSessions`: the fixed queue one person answers, and the compare-and-set that
//! ends it.
//!
//! `strata`, `excluded` and `queue` are JSON read back whole and never filtered on.

use rusqlite::{params, Connection, ErrorCode, OptionalExtension, Row};

use lighttrack_core::{LabelSession, SessionEnd, SessionStatus};

use crate::codec::{fmt_ts, parse_ts};
use crate::{Result, StoreError};

const COLS: &str = "id, project_id, benchmark_id, matrix_id, rubric_id, rubric_version, judge, \
     dimension, threshold, labeler, blind, budget, strata, excluded, queue, status, stop_reason, \
     calibration_id, created_at, finished_at";

/// The page ceiling a listing may ask for; a session row carries its whole queue.
pub(crate) const MAX_LIST: usize = 200;

pub(super) fn insert(conn: &Connection, s: &LabelSession) -> Result<()> {
    conn.execute(
        &format!(
            "INSERT INTO label_sessions ({COLS}) VALUES \
             (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20)"
        ),
        params![
            s.id,
            s.project_id,
            s.benchmark_id,
            s.matrix_id,
            s.rubric_id,
            s.rubric_version.map(|v| v as i64),
            s.judge,
            s.dimension,
            s.threshold,
            s.labeler,
            s.blind as i64,
            s.budget as i64,
            serde_json::to_string(&s.strata)?,
            serde_json::to_string(&s.excluded)?,
            serde_json::to_string(&s.queue)?,
            s.status.as_str(),
            s.stop_reason,
            s.calibration_id,
            fmt_ts(s.created_at),
            s.finished_at.map(fmt_ts),
        ],
    )
    .map_err(|e| match &e {
        rusqlite::Error::SqliteFailure(f, _) if f.code == ErrorCode::ConstraintViolation => {
            StoreError::Conflict(format!("label session '{}' already exists", s.id))
        }
        _ => e.into(),
    })?;
    Ok(())
}

pub(super) fn get(
    conn: &Connection,
    project: Option<&str>,
    id: &str,
) -> Result<Option<LabelSession>> {
    let raw = conn
        .query_row(
            &format!(
                "SELECT {COLS} FROM label_sessions WHERE id = ?1{}",
                super::scope_and(2)
            ),
            params![id, project],
            map_raw,
        )
        .optional()?;
    raw.map(from_raw).transpose()
}

pub(super) fn list(
    conn: &Connection,
    project: Option<&str>,
    limit: usize,
) -> Result<Vec<LabelSession>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {COLS} FROM label_sessions WHERE (?1 IS NULL OR project_id = ?1) \
         ORDER BY created_at DESC, id DESC LIMIT ?2"
    ))?;
    let raws = stmt
        .query_map(params![project, limit.clamp(1, MAX_LIST) as i64], map_raw)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    raws.into_iter().map(from_raw).collect()
}

/// One statement: the row changes only while it is still `open`, so the caller that sees `true`
/// is the only one that ended this session.
pub(super) fn finish(
    conn: &Connection,
    project: Option<&str>,
    id: &str,
    end: &SessionEnd,
) -> Result<bool> {
    let changed = conn.execute(
        &format!(
            "UPDATE label_sessions SET status = ?3, stop_reason = ?4, calibration_id = ?5, \
             finished_at = ?6 WHERE id = ?1 AND status = 'open'{}",
            super::scope_and(2)
        ),
        params![
            id,
            project,
            end.status.as_str(),
            end.stop_reason,
            end.calibration_id,
            fmt_ts(end.finished_at),
        ],
    )?;
    Ok(changed == 1)
}

struct Raw {
    head: (String, String, String, String, Option<String>, Option<i64>),
    what: (String, Option<String>, f64, String, i64, i64),
    json: (String, String, String),
    end: (
        String,
        Option<String>,
        Option<String>,
        String,
        Option<String>,
    ),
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
        what: (
            r.get(6)?,
            r.get(7)?,
            r.get(8)?,
            r.get(9)?,
            r.get(10)?,
            r.get(11)?,
        ),
        json: (r.get(12)?, r.get(13)?, r.get(14)?),
        end: (r.get(15)?, r.get(16)?, r.get(17)?, r.get(18)?, r.get(19)?),
    })
}

fn from_raw(r: Raw) -> Result<LabelSession> {
    Ok(LabelSession {
        id: r.head.0,
        project_id: r.head.1,
        benchmark_id: r.head.2,
        matrix_id: r.head.3,
        rubric_id: r.head.4,
        rubric_version: r.head.5.map(|v| v.max(0) as u32),
        judge: r.what.0,
        dimension: r.what.1,
        threshold: r.what.2,
        labeler: r.what.3,
        blind: r.what.4 != 0,
        budget: r.what.5.max(0) as u32,
        strata: serde_json::from_str(&r.json.0)?,
        excluded: serde_json::from_str(&r.json.1)?,
        queue: serde_json::from_str(&r.json.2)?,
        status: SessionStatus::parse(&r.end.0),
        stop_reason: r.end.1,
        calibration_id: r.end.2,
        created_at: parse_ts(&r.end.3)?,
        finished_at: r.end.4.as_deref().map(parse_ts).transpose()?,
    })
}
