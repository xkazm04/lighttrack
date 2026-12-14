//! `Surface::LabelSessions`: the fixed queue one person answers, and the compare-and-set that
//! ends it. `strata`, `excluded` and `queue` are JSON strings in TEXT columns, as on SQLite.

use sqlx::postgres::{PgPool, PgRow};
use sqlx::Row;

use lighttrack_core::{LabelSession, SessionEnd, SessionStatus};
use lighttrack_store::{Result, StoreError};

use crate::util::{fmt_ts, parse_ts, pgerr};

const COLS: &str = "id, project_id, benchmark_id, matrix_id, rubric_id, rubric_version, judge, \
     dimension, threshold, labeler, blind, budget, strata, excluded, queue, status, stop_reason, \
     calibration_id, created_at, finished_at";

/// Mirrors the SQLite backend's page ceiling.
const MAX_LIST: usize = 200;

pub(crate) async fn insert(pool: &PgPool, s: &LabelSession) -> Result<()> {
    sqlx::query(&format!(
        "INSERT INTO label_sessions ({COLS}) VALUES \
         ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17,$18,$19,$20)"
    ))
    .bind(s.id.clone())
    .bind(s.project_id.clone())
    .bind(s.benchmark_id.clone())
    .bind(s.matrix_id.clone())
    .bind(s.rubric_id.clone())
    .bind(s.rubric_version.map(|v| v as i32))
    .bind(s.judge.clone())
    .bind(s.dimension.clone())
    .bind(s.threshold)
    .bind(s.labeler.clone())
    .bind(s.blind)
    .bind(s.budget as i32)
    .bind(serde_json::to_string(&s.strata)?)
    .bind(serde_json::to_string(&s.excluded)?)
    .bind(serde_json::to_string(&s.queue)?)
    .bind(s.status.as_str())
    .bind(s.stop_reason.clone())
    .bind(s.calibration_id.clone())
    .bind(fmt_ts(s.created_at))
    .bind(s.finished_at.map(fmt_ts))
    .execute(pool)
    .await
    .map_err(|e| match &e {
        sqlx::Error::Database(db) if db.code().as_deref() == Some("23505") => {
            StoreError::Conflict(format!("label session '{}' already exists", s.id))
        }
        _ => pgerr(e),
    })?;
    Ok(())
}

pub(crate) async fn get(
    pool: &PgPool,
    project: Option<&str>,
    id: &str,
) -> Result<Option<LabelSession>> {
    let row = sqlx::query(&format!(
        "SELECT {COLS} FROM label_sessions \
         WHERE id = $1 AND ($2::text IS NULL OR project_id = $2)"
    ))
    .bind(id.to_string())
    .bind(project.map(str::to_string))
    .fetch_optional(pool)
    .await
    .map_err(pgerr)?;
    row.as_ref().map(from_row).transpose()
}

pub(crate) async fn list(
    pool: &PgPool,
    project: Option<&str>,
    limit: usize,
) -> Result<Vec<LabelSession>> {
    let rows = sqlx::query(&format!(
        "SELECT {COLS} FROM label_sessions WHERE ($1::text IS NULL OR project_id = $1) \
         ORDER BY created_at DESC, id DESC LIMIT $2"
    ))
    .bind(project.map(str::to_string))
    .bind(limit.clamp(1, MAX_LIST) as i64)
    .fetch_all(pool)
    .await
    .map_err(pgerr)?;
    rows.iter().map(from_row).collect()
}

/// One statement: the row changes only while it is still `open`, so the caller that sees `true`
/// is the only one that ended this session, on any number of replicas.
pub(crate) async fn finish(
    pool: &PgPool,
    project: Option<&str>,
    id: &str,
    end: &SessionEnd,
) -> Result<bool> {
    let done = sqlx::query(
        "UPDATE label_sessions SET status = $3, stop_reason = $4, calibration_id = $5, \
         finished_at = $6 \
         WHERE id = $1 AND status = 'open' AND ($2::text IS NULL OR project_id = $2)",
    )
    .bind(id.to_string())
    .bind(project.map(str::to_string))
    .bind(end.status.as_str())
    .bind(end.stop_reason.clone())
    .bind(end.calibration_id.clone())
    .bind(fmt_ts(end.finished_at))
    .execute(pool)
    .await
    .map_err(pgerr)?;
    Ok(done.rows_affected() == 1)
}

fn from_row(r: &PgRow) -> Result<LabelSession> {
    let text = |i: usize| -> Result<String> { r.try_get(i).map_err(pgerr) };
    let opt = |i: usize| -> Result<Option<String>> { r.try_get(i).map_err(pgerr) };
    Ok(LabelSession {
        id: text(0)?,
        project_id: text(1)?,
        benchmark_id: text(2)?,
        matrix_id: text(3)?,
        rubric_id: opt(4)?,
        rubric_version: r
            .try_get::<Option<i32>, _>(5)
            .map_err(pgerr)?
            .map(|v| v.max(0) as u32),
        judge: text(6)?,
        dimension: opt(7)?,
        threshold: r.try_get(8).map_err(pgerr)?,
        labeler: text(9)?,
        blind: r.try_get(10).map_err(pgerr)?,
        budget: r.try_get::<i32, _>(11).map_err(pgerr)?.max(0) as u32,
        strata: serde_json::from_str(&text(12)?)?,
        excluded: serde_json::from_str(&text(13)?)?,
        queue: serde_json::from_str(&text(14)?)?,
        status: SessionStatus::parse(&text(15)?),
        stop_reason: opt(16)?,
        calibration_id: opt(17)?,
        created_at: parse_ts(&text(18)?)?,
        finished_at: opt(19)?.as_deref().map(parse_ts).transpose()?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::util::select_list_names;

    /// `from_row` reads by position, so the `COLS` order is load-bearing.
    #[test]
    fn the_select_list_matches_the_positional_reads() {
        let names = select_list_names(COLS);
        assert_eq!(names.len(), 20);
        assert_eq!(names[5], "rubric_version");
        assert_eq!(names[10], "blind");
        assert_eq!(names[14], "queue");
        assert_eq!(names[19], "finished_at");
    }
}
