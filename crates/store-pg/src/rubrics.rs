//! Rubrics (structured, weighted judging criteria).

use sqlx::postgres::{PgPool, PgRow};
use sqlx::Row;

use lighttrack_core::Rubric;
use lighttrack_store::Result;

use crate::util::{fmt_ts, parse_ts, pgerr};

const COLS: &str =
    "id, project_id, name, dimensions, threshold, created_at, version, supersedes, context, \
     hide_expected";

pub(crate) async fn create(pool: &PgPool, r: &Rubric) -> Result<()> {
    let dims = serde_json::to_string(&r.dimensions)?;
    sqlx::query(
        "INSERT INTO rubrics \
         (id, project_id, name, dimensions, threshold, created_at, version, supersedes, context, \
          hide_expected) \
         VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10)",
    )
    .bind(r.id.clone())
    .bind(r.project_id.clone())
    .bind(r.name.clone())
    .bind(dims)
    .bind(r.threshold)
    .bind(fmt_ts(r.created_at))
    .bind(r.version as i32)
    .bind(r.supersedes.clone())
    .bind(r.context.clone())
    .bind(r.hide_expected)
    .execute(pool)
    .await
    .map_err(pgerr)?;
    Ok(())
}

pub(crate) async fn get(pool: &PgPool, project: Option<&str>, id: &str) -> Result<Option<Rubric>> {
    let row = sqlx::query(&format!(
        "SELECT {COLS} FROM rubrics WHERE id = $1 AND ($2::text IS NULL OR project_id = $2)"
    ))
    .bind(id.to_string())
    .bind(project.map(str::to_string))
    .fetch_optional(pool)
    .await
    .map_err(pgerr)?;
    row.as_ref().map(from_row).transpose()
}

pub(crate) async fn list(pool: &PgPool, project: &str) -> Result<Vec<Rubric>> {
    let rows = sqlx::query(&format!(
        "SELECT {COLS} FROM rubrics WHERE project_id = $1 ORDER BY created_at DESC"
    ))
    .bind(project.to_string())
    .fetch_all(pool)
    .await
    .map_err(pgerr)?;
    rows.iter().map(from_row).collect()
}

fn from_row(row: &PgRow) -> Result<Rubric> {
    let dims: String = row.try_get(3).map_err(pgerr)?;
    let created_at: String = row.try_get(5).map_err(pgerr)?;
    Ok(Rubric {
        id: row.try_get(0).map_err(pgerr)?,
        project_id: row.try_get(1).map_err(pgerr)?,
        name: row.try_get(2).map_err(pgerr)?,
        dimensions: serde_json::from_str(&dims)?,
        threshold: row.try_get(4).map_err(pgerr)?,
        created_at: parse_ts(&created_at)?,
        // A row written before versioning is generation 1 - the same reading `Rubric`'s serde
        // default takes, so a stored rubric and a posted one agree.
        version: row
            .try_get::<Option<i32>, _>(6)
            .map_err(pgerr)?
            .unwrap_or(1)
            .max(1) as u32,
        supersedes: row.try_get(7).map_err(pgerr)?,
        context: row.try_get(8).map_err(pgerr)?,
        // NULL on every row written before the column: the judge was shown the expected answer.
        hide_expected: row
            .try_get::<Option<bool>, _>(9)
            .map_err(pgerr)?
            .unwrap_or(false),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cols_match_the_schema_model() {
        use lighttrack_store::schema::{tables, Dialect};
        assert_eq!(COLS, tables::RUBRICS.select_list(Dialect::Postgres));
    }
}
