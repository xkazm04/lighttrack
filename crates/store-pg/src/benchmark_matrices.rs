//! `benchmark_matrices`: the stored cross-target verdict of a comparison. Append-only.
//!
//! `run_ids` and `summary` are JSON strings in TEXT columns (the schema model's `Json` kind), as on
//! SQLite, so the stored verdict reads back byte-for-byte what the runner posted.

use sqlx::postgres::{PgPool, PgRow};
use sqlx::Row;

use lighttrack_core::BenchmarkMatrix;
use lighttrack_store::{Result, StoreError};

use crate::util::{fmt_ts, parse_ts, pgerr};

const COLS: &str = "id, benchmark_id, project_id, status, n_cases, run_ids, summary, created_at";

/// Mirrors the SQLite backend's page ceiling.
const MAX_LIST: usize = 200;

pub(crate) async fn insert(pool: &PgPool, m: &BenchmarkMatrix) -> Result<()> {
    sqlx::query(&format!(
        "INSERT INTO benchmark_matrices ({COLS}) VALUES ($1,$2,$3,$4,$5,$6,$7,$8)"
    ))
    .bind(m.id.clone())
    .bind(m.benchmark_id.clone())
    .bind(m.project_id.clone())
    .bind(m.status.clone())
    .bind(m.n_cases as i32)
    .bind(serde_json::to_string(&m.run_ids)?)
    .bind(serde_json::to_string(&m.summary)?)
    .bind(fmt_ts(m.created_at))
    .execute(pool)
    .await
    .map_err(|e| match &e {
        sqlx::Error::Database(db) if db.code().as_deref() == Some("23505") => {
            StoreError::Conflict(format!("matrix '{}' already exists", m.id))
        }
        _ => pgerr(e),
    })?;
    Ok(())
}

pub(crate) async fn get(
    pool: &PgPool,
    project: Option<&str>,
    benchmark_id: &str,
    matrix_id: Option<&str>,
) -> Result<Option<BenchmarkMatrix>> {
    let row = sqlx::query(&format!(
        "SELECT {COLS} FROM benchmark_matrices \
         WHERE benchmark_id = $1 AND ($2::text IS NULL OR project_id = $2) \
           AND ($3::text IS NULL OR id = $3) \
         ORDER BY created_at DESC, id DESC LIMIT 1"
    ))
    .bind(benchmark_id.to_string())
    .bind(project.map(str::to_string))
    .bind(matrix_id.map(str::to_string))
    .fetch_optional(pool)
    .await
    .map_err(pgerr)?;
    row.as_ref().map(from_row).transpose()
}

pub(crate) async fn list(
    pool: &PgPool,
    project: Option<&str>,
    benchmark_id: &str,
    limit: usize,
) -> Result<Vec<BenchmarkMatrix>> {
    let rows = sqlx::query(&format!(
        "SELECT {COLS} FROM benchmark_matrices \
         WHERE benchmark_id = $1 AND ($2::text IS NULL OR project_id = $2) \
         ORDER BY created_at DESC, id DESC LIMIT $3"
    ))
    .bind(benchmark_id.to_string())
    .bind(project.map(str::to_string))
    .bind(limit.clamp(1, MAX_LIST) as i64)
    .fetch_all(pool)
    .await
    .map_err(pgerr)?;
    rows.iter().map(from_row).collect()
}

fn from_row(r: &PgRow) -> Result<BenchmarkMatrix> {
    let run_ids: String = r.try_get(5).map_err(pgerr)?;
    let summary: String = r.try_get(6).map_err(pgerr)?;
    let created_at: String = r.try_get(7).map_err(pgerr)?;
    Ok(BenchmarkMatrix {
        id: r.try_get(0).map_err(pgerr)?,
        benchmark_id: r.try_get(1).map_err(pgerr)?,
        project_id: r.try_get(2).map_err(pgerr)?,
        status: r.try_get(3).map_err(pgerr)?,
        n_cases: r.try_get::<i32, _>(4).map_err(pgerr)?.max(0) as u32,
        run_ids: serde_json::from_str(&run_ids)?,
        summary: serde_json::from_str(&summary)?,
        created_at: parse_ts(&created_at)?,
    })
}
