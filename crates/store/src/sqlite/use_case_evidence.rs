//! Which benchmarks certify a declared use case, and the newest finished run of each use case's
//! certifiers - the read the coverage report's evidence column is built from.

use rusqlite::{params, Connection};

use lighttrack_core::Benchmark;

use super::benchmarks::{
    bench_from_raw, map_bench, map_run_at, run_from_raw, BENCH_COLS, RUN_COLS,
};
use crate::{Result, UseCaseEvidenceRow};

pub(super) fn benchmarks_for(
    conn: &Connection,
    project: &str,
    key: &str,
) -> Result<Vec<Benchmark>> {
    let sql = format!(
        "SELECT {BENCH_COLS} FROM benchmarks WHERE project_id = ?1 AND use_case = ?2 \
         ORDER BY created_at DESC, id DESC"
    );
    let mut stmt = conn.prepare(&sql)?;
    let raws = stmt
        .query_map(params![project, key], map_bench)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    raws.into_iter().map(bench_from_raw).collect()
}

/// One row per use case that has a finished run, picked by `ROW_NUMBER()` over `started_at DESC,
/// id DESC` - the same tie-break `list_runs` pins, so a repeated read names the same run.
///
/// `running` and `cancelled` are excluded: a run still in flight or stopped by an operator has no
/// verdict to certify with. The use case then reads as having no evidence, which is the truth.
pub(super) fn latest(conn: &Connection, project: &str) -> Result<Vec<UseCaseEvidenceRow>> {
    let cols = RUN_COLS
        .split(", ")
        .map(|c| format!("r.{}", c.trim()))
        .collect::<Vec<_>>()
        .join(", ");
    let sql = format!(
        "SELECT x.use_case, x.bid, x.bname, {cols} FROM benchmark_runs r JOIN ( \
           SELECT b.use_case AS use_case, b.id AS bid, b.name AS bname, r2.id AS rid, \
                  ROW_NUMBER() OVER (PARTITION BY b.use_case \
                                     ORDER BY r2.started_at DESC, r2.id DESC) AS rn \
             FROM benchmarks b JOIN benchmark_runs r2 ON r2.benchmark_id = b.id \
            WHERE b.project_id = ?1 AND b.use_case IS NOT NULL \
              AND r2.status NOT IN ('running', 'cancelled')) x ON x.rid = r.id \
         WHERE x.rn = 1 ORDER BY x.use_case"
    );
    let mut stmt = conn.prepare(&sql)?;
    let raws = stmt
        .query_map(params![project], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                map_run_at(row, 3)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    raws.into_iter()
        .map(|(use_case, benchmark_id, benchmark_name, run)| {
            Ok(UseCaseEvidenceRow {
                use_case,
                benchmark_id,
                benchmark_name,
                run: run_from_raw(run)?,
            })
        })
        .collect()
}
