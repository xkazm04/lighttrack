//! Which benchmarks certify a declared use case, and the newest finished run of each use case's
//! certifiers. Mirrors `lighttrack-store`'s SQLite module of the same name.

use sqlx::{PgPool, Row};

use lighttrack_core::Benchmark;
use lighttrack_store::{Result, UseCaseEvidenceRow};

use crate::benchmarks::{bench_from_row, run_from_row, BENCH_COLS, RUN_COLS};
use crate::util::pgerr;

pub(crate) async fn benchmarks_for(
    pool: &PgPool,
    project: &str,
    key: &str,
) -> Result<Vec<Benchmark>> {
    let rows = sqlx::query(&format!(
        "SELECT {BENCH_COLS} FROM benchmarks WHERE project_id = $1 AND use_case = $2 \
         ORDER BY created_at DESC, id DESC"
    ))
    .bind(project.to_string())
    .bind(key.to_string())
    .fetch_all(pool)
    .await
    .map_err(pgerr)?;
    rows.iter().map(bench_from_row).collect()
}

/// One row per use case with a finished run, by `ROW_NUMBER()` over `started_at DESC, id DESC`
/// (the tie-break `list_runs` pins). `running` and `cancelled` runs certify nothing and are
/// skipped, so a use case with only those reads as having no evidence.
pub(crate) async fn latest(pool: &PgPool, project: &str) -> Result<Vec<UseCaseEvidenceRow>> {
    let cols = RUN_COLS
        .split(", ")
        .map(|c| format!("r.{}", c.trim()))
        .collect::<Vec<_>>()
        .join(", ");
    let rows = sqlx::query(&format!(
        "SELECT {cols}, x.use_case, x.bid, x.bname FROM benchmark_runs r JOIN ( \
           SELECT b.use_case AS use_case, b.id AS bid, b.name AS bname, r2.id AS rid, \
                  ROW_NUMBER() OVER (PARTITION BY b.use_case \
                                     ORDER BY r2.started_at DESC, r2.id DESC) AS rn \
             FROM benchmarks b JOIN benchmark_runs r2 ON r2.benchmark_id = b.id \
            WHERE b.project_id = $1 AND b.use_case IS NOT NULL \
              AND r2.status NOT IN ('running', 'cancelled')) x ON x.rid = r.id \
         WHERE x.rn = 1 ORDER BY x.use_case"
    ))
    .bind(project.to_string())
    .fetch_all(pool)
    .await
    .map_err(pgerr)?;
    let base = RUN_COLS.split(", ").count();
    rows.iter()
        .map(|row| {
            Ok(UseCaseEvidenceRow {
                run: run_from_row(row)?,
                use_case: row.try_get(base).map_err(pgerr)?,
                benchmark_id: row.try_get(base + 1).map_err(pgerr)?,
                benchmark_name: row.try_get(base + 2).map_err(pgerr)?,
            })
        })
        .collect()
}
