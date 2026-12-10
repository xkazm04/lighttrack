//! Scores: persist judge verdicts; read them back.

use sqlx::postgres::{PgPool, PgRow};
use sqlx::Row;

use lighttrack_core::{Score, ScoreDetail, ScoreKind};
use lighttrack_store::{Result, ScoreFilter};

use crate::util::{fmt_ts, parse_ts, pgerr};

pub(crate) const COLS: &str =
    "id, project_id, event_id, rubric, value, \"max\", pass, reasoning, detail, \
    run_id, case_index, scored_by, cost_usd, created_at, rubric_id, kind";

pub(crate) async fn insert(pool: &PgPool, s: &Score) -> Result<()> {
    // Verdict provenance rides as JSON in one column (as on SQLite): it is read back whole with the
    // score and never filtered on, so a per-dimension table would buy nothing but joins.
    let detail = match &s.detail {
        Some(d) if !d.is_empty() => {
            Some(serde_json::to_string(d).map_err(lighttrack_store::StoreError::from)?)
        }
        _ => None,
    };
    sqlx::query(
        "INSERT INTO scores (id, project_id, event_id, rubric, value, \"max\", pass, \
         reasoning, detail, run_id, case_index, scored_by, cost_usd, created_at, \
         rubric_id, kind) \
         VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16)",
    )
    .bind(s.id.clone())
    .bind(s.project_id.clone())
    .bind(s.event_id.clone())
    .bind(s.rubric.clone())
    .bind(s.value)
    .bind(s.max)
    .bind(s.pass.map(|b| b as i64))
    .bind(s.reasoning.clone())
    .bind(detail)
    .bind(s.run_id.clone())
    .bind(s.case_index.map(|i| i as i64))
    .bind(s.scored_by.clone())
    .bind(s.cost_usd)
    .bind(fmt_ts(s.created_at))
    .bind(s.rubric_id.clone())
    .bind(s.kind.as_str())
    .execute(pool)
    .await
    // A duplicate id is a typed Conflict (as on SQLite), so a replay is never a 500.
    .map_err(|e| match &e {
        sqlx::Error::Database(db) if db.code().as_deref() == Some("23505") => {
            lighttrack_store::StoreError::Conflict(format!("score '{}' already exists", s.id))
        }
        _ => pgerr(e),
    })?;
    Ok(())
}

/// One verdict by id, inside the caller's scope (`None` = admin).
pub(crate) async fn get(pool: &PgPool, project: Option<&str>, id: &str) -> Result<Option<Score>> {
    let row = sqlx::query(&format!(
        "SELECT {COLS} FROM scores WHERE id = $1 AND ($2::text IS NULL OR project_id = $2)"
    ))
    .bind(id.to_string())
    .bind(project.map(str::to_string))
    .fetch_optional(pool)
    .await
    .map_err(pgerr)?;
    row.as_ref().map(from_row).transpose()
}

/// Every case result recorded for one benchmark run, in case order. Rides `idx_scores_run`.
/// `project` is the caller's authorization scope (`None` = admin), applied in the query so a
/// project key can never read another project's run.
pub(crate) async fn list_by_run(
    pool: &PgPool,
    run_id: &str,
    project: Option<&str>,
    limit: usize,
) -> Result<Vec<Score>> {
    // `case_index IS NULL` leads the ORDER BY so NULL placement matches SQLite (which sorts NULLs
    // first) instead of Postgres' default NULLS LAST — one order, asserted once in conformance.
    let rows = sqlx::query(&format!(
        "SELECT {COLS} FROM scores WHERE run_id = $1 AND ($2::text IS NULL OR project_id = $2) \
         ORDER BY (case_index IS NULL), case_index, created_at LIMIT $3"
    ))
    .bind(run_id.to_string())
    .bind(project.map(str::to_string))
    .bind(limit as i64)
    .fetch_all(pool)
    .await
    .map_err(pgerr)?;
    rows.iter().map(from_row).collect()
}

pub(crate) async fn list(pool: &PgPool, project: Option<&str>, limit: usize) -> Result<Vec<Score>> {
    let rows = match project {
        Some(p) => {
            sqlx::query(&format!(
                "SELECT {COLS} FROM scores WHERE project_id = $1 ORDER BY created_at DESC LIMIT $2"
            ))
            .bind(p.to_string())
            .bind(limit as i64)
            .fetch_all(pool)
            .await
        }
        None => {
            sqlx::query(&format!(
                "SELECT {COLS} FROM scores ORDER BY created_at DESC LIMIT $1"
            ))
            .bind(limit as i64)
            .fetch_all(pool)
            .await
        }
    }
    .map_err(pgerr)?;
    rows.iter().map(from_row).collect()
}

/// The subset of `event_ids` that already carry at least one score. `= ANY($1)` over the id array
/// rides `idx_scores_event`; scoped to the given ids so it never scans the whole scores table.
pub(crate) async fn scored_event_ids(
    pool: &PgPool,
    project: Option<&str>,
    event_ids: &[String],
) -> Result<Vec<String>> {
    if event_ids.is_empty() {
        return Ok(Vec::new());
    }
    let rows = sqlx::query(
        "SELECT DISTINCT event_id FROM scores \
         WHERE event_id = ANY($1) AND event_id IS NOT NULL \
           AND ($2::text IS NULL OR project_id = $2)",
    )
    .bind(event_ids)
    .bind(project.map(str::to_string))
    .fetch_all(pool)
    .await
    .map_err(pgerr)?;
    rows.iter()
        .map(|r| r.try_get::<String, _>(0).map_err(pgerr))
        .collect()
}

pub(crate) fn from_row(row: &PgRow) -> Result<Score> {
    let created_at: String = row.try_get(13).map_err(pgerr)?;
    // A detail blob written by a newer/other writer must not sink the whole listing: an unreadable
    // one degrades to `None` (the score's scalar is still true) rather than erroring the query.
    let detail = row
        .try_get::<Option<String>, _>(8)
        .map_err(pgerr)?
        .as_deref()
        .and_then(|j| serde_json::from_str::<ScoreDetail>(j).ok());
    Ok(Score {
        id: row.try_get(0).map_err(pgerr)?,
        project_id: row.try_get(1).map_err(pgerr)?,
        event_id: row.try_get(2).map_err(pgerr)?,
        rubric: row.try_get(3).map_err(pgerr)?,
        value: row.try_get(4).map_err(pgerr)?,
        max: row.try_get(5).map_err(pgerr)?,
        pass: row
            .try_get::<Option<i64>, _>(6)
            .map_err(pgerr)?
            .map(|v| v != 0),
        reasoning: row.try_get(7).map_err(pgerr)?,
        detail,
        run_id: row.try_get(9).map_err(pgerr)?,
        case_index: row
            .try_get::<Option<i64>, _>(10)
            .map_err(pgerr)?
            .map(|i| i as u32),
        scored_by: row.try_get(11).map_err(pgerr)?,
        cost_usd: row.try_get(12).map_err(pgerr)?,
        created_at: parse_ts(&created_at)?,
        rubric_id: row.try_get(14).map_err(pgerr)?,
        // A stored kind this binary does not know reads as `Other`; a row written before the column
        // existed reads as `Freeform`, the pre-typing default. Neither errors the listing — one
        // verdict from a newer producer must not take a whole page down.
        kind: match row
            .try_get::<Option<String>, _>(15)
            .map_err(pgerr)?
            .as_deref()
        {
            None => ScoreKind::Freeform,
            Some(k) => ScoreKind::parse(k).unwrap_or(ScoreKind::Other),
        },
    })
}

/// Filtered listing — the Postgres port of `sqlite/scores.rs::list_filtered`, held to the same
/// semantics by the shared conformance suite.
pub(crate) async fn list_filtered(
    pool: &PgPool,
    project: Option<&str>,
    filter: &ScoreFilter,
    limit: usize,
) -> Result<Vec<Score>> {
    let mut conds: Vec<String> = Vec::new();
    let mut binds: Vec<String> = Vec::new();
    if let Some(p) = project {
        binds.push(p.to_string());
        conds.push(format!("project_id = ${}", binds.len()));
    }
    if let Some(r) = &filter.rubric_id {
        binds.push(r.clone());
        conds.push(format!("rubric_id = ${}", binds.len()));
    }
    if let Some(k) = &filter.kind {
        binds.push(k.clone());
        let n = binds.len();
        // NULL reads back as `freeform`, so the `freeform` filter must match a pre-typing row too —
        // otherwise "show me the ad-hoc verdicts" silently omits most of them.
        if k == ScoreKind::Freeform.as_str() {
            conds.push(format!("(kind IS NULL OR kind = ${n})"));
        } else {
            conds.push(format!("kind = ${n}"));
        }
    }
    if let Some(j) = &filter.scored_by {
        binds.push(j.clone());
        conds.push(format!("scored_by = ${}", binds.len()));
    }
    if let Some(d) = &filter.dimension {
        // `detail` is TEXT JSON (possibly ''). CASE fixes evaluation order (AND does not), so only an
        // object-shaped blob is cast and a legacy or foreign row cannot fail the whole listing; the
        // lax jsonpath tolerates a non-array `dimensions`.
        binds.push(d.clone());
        conds.push(format!(
            "(CASE WHEN detail ~ '^\\s*\\{{' THEN jsonb_path_exists(detail::jsonb, \
             '$.dimensions[*] ? (@.key == $k)', jsonb_build_object('k', ${}::text)) ELSE false END)",
            binds.len()
        ));
    }
    let where_clause = if conds.is_empty() {
        String::new()
    } else {
        format!("WHERE {} ", conds.join(" AND "))
    };
    let sql = format!(
        "SELECT {COLS} FROM scores {where_clause}ORDER BY created_at DESC LIMIT ${}",
        binds.len() + 1
    );
    let mut q = sqlx::query(&sql);
    for b in &binds {
        q = q.bind(b.clone());
    }
    let rows = q.bind(limit as i64).fetch_all(pool).await.map_err(pgerr)?;
    rows.iter().map(from_row).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::util::select_list_names;

    /// `from_row` reads by position; adding a column mid-list without moving the reads shifts every
    /// field after it, and most are strings, so nothing would fail to compile.
    #[test]
    fn cols_match_the_positions_from_row_reads() {
        let names = select_list_names(COLS);
        assert_eq!(
            names,
            [
                "id",
                "project_id",
                "event_id",
                "rubric",
                "value",
                "\"max\"",
                "pass",
                "reasoning",
                "detail",
                "run_id",
                "case_index",
                "scored_by",
                "cost_usd",
                "created_at",
                "rubric_id",
                "kind"
            ]
        );
    }

    /// `traces::list_scores_by_trace` aliases these columns by splitting on ", " and prefixing each
    /// with `s.`. That is only correct while every entry is a bare identifier: a `COALESCE(a, b)` or
    /// an `AS` alias here would be split mid-expression and produce invalid SQL for the join read.
    #[test]
    fn cols_stay_bare_identifiers_for_the_trace_join() {
        for c in COLS.split(", ") {
            let c = c.trim();
            assert!(
                !c.contains('(') && !c.contains(" AS ") && !c.contains(' '),
                "score column {c:?} is not a bare identifier"
            );
        }
    }

    /// The Postgres list must be the schema model's (M14). The SQLite backend now derives its own
    /// from `Table::select_list`; this side is still hand-written because the mapper's positions
    /// cannot be re-verified without a live database, so the model is asserted against it instead —
    /// which fails the moment a column is added to one and not the other.
    #[test]
    fn cols_match_the_schema_model() {
        use lighttrack_store::schema::{tables, Dialect};
        assert_eq!(COLS, tables::SCORES.select_list(Dialect::Postgres));
    }
}
