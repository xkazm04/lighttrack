//! `benchmark_matrices`: the stored cross-target verdict of a comparison. Append-only.

use rusqlite::{params, Connection, ErrorCode, OptionalExtension, Row};

use lighttrack_core::BenchmarkMatrix;

use crate::codec::{fmt_ts, parse_ts};
use crate::{Result, StoreError};

const COLS: &str = "id, benchmark_id, project_id, status, n_cases, run_ids, summary, created_at";

/// The page ceiling a read may ask for; a matrix summary is kilobytes, so this bounds one response.
pub(crate) const MAX_LIST: usize = 200;

pub(super) fn insert(conn: &Connection, m: &BenchmarkMatrix) -> Result<()> {
    conn.execute(
        &format!("INSERT INTO benchmark_matrices ({COLS}) VALUES (?1,?2,?3,?4,?5,?6,?7,?8)"),
        params![
            m.id,
            m.benchmark_id,
            m.project_id,
            m.status,
            m.n_cases as i64,
            serde_json::to_string(&m.run_ids)?,
            serde_json::to_string(&m.summary)?,
            fmt_ts(m.created_at),
        ],
    )
    .map_err(|e| match &e {
        rusqlite::Error::SqliteFailure(f, _) if f.code == ErrorCode::ConstraintViolation => {
            StoreError::Conflict(format!("matrix '{}' already exists", m.id))
        }
        _ => e.into(),
    })?;
    Ok(())
}

/// One matrix of `benchmark_id`, or the newest when `matrix_id` is `None`. `project` confines the
/// read, so another tenant's matrix is simply not found.
pub(super) fn get(
    conn: &Connection,
    project: Option<&str>,
    benchmark_id: &str,
    matrix_id: Option<&str>,
) -> Result<Option<BenchmarkMatrix>> {
    let raw = conn
        .query_row(
            &format!(
                "SELECT {COLS} FROM benchmark_matrices \
                 WHERE benchmark_id = ?1 AND (?2 IS NULL OR project_id = ?2) \
                   AND (?3 IS NULL OR id = ?3) \
                 ORDER BY created_at DESC, id DESC LIMIT 1"
            ),
            params![benchmark_id, project, matrix_id],
            map_raw,
        )
        .optional()?;
    raw.map(from_raw).transpose()
}

pub(super) fn list(
    conn: &Connection,
    project: Option<&str>,
    benchmark_id: &str,
    limit: usize,
) -> Result<Vec<BenchmarkMatrix>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {COLS} FROM benchmark_matrices \
         WHERE benchmark_id = ?1 AND (?2 IS NULL OR project_id = ?2) \
         ORDER BY created_at DESC, id DESC LIMIT ?3"
    ))?;
    let raws = stmt
        .query_map(
            params![benchmark_id, project, limit.clamp(1, MAX_LIST) as i64],
            map_raw,
        )?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    raws.into_iter().map(from_raw).collect()
}

type Raw = (String, String, String, String, i64, String, String, String);

fn map_raw(r: &Row) -> rusqlite::Result<Raw> {
    Ok((
        r.get(0)?,
        r.get(1)?,
        r.get(2)?,
        r.get(3)?,
        r.get(4)?,
        r.get(5)?,
        r.get(6)?,
        r.get(7)?,
    ))
}

fn from_raw(r: Raw) -> Result<BenchmarkMatrix> {
    Ok(BenchmarkMatrix {
        id: r.0,
        benchmark_id: r.1,
        project_id: r.2,
        status: r.3,
        n_cases: r.4.max(0) as u32,
        run_ids: serde_json::from_str(&r.5)?,
        summary: serde_json::from_str(&r.6)?,
        created_at: parse_ts(&r.7)?,
    })
}
