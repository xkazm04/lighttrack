//! `Surface::FailureModes`: the versioned failure-mode lists (M34).
//!
//! The same statements as the SQLite backend, with `$n` binds. Both that change a row carry
//! `status = 'draft'`, so a frozen version is out of reach from any replica.

use lighttrack_core::time::Timestamp;
use sqlx::postgres::{PgPool, PgRow};
use sqlx::Row;

use lighttrack_core::{FailureTaxonomy, TaxonomyStatus};
use lighttrack_store::{Result, StoreError};

use crate::util::{fmt_ts, parse_enum, parse_ts, pgerr};

const COLS: &str = "id, project_id, name, version, status, modes, traces_read, last_new_mode_at, \
     proposed_by, created_at, frozen_at, frozen_by";

/// A taken `(project, name, version)` is a [`StoreError::Conflict`], never an overwrite.
pub(crate) async fn insert(pool: &PgPool, t: &FailureTaxonomy) -> Result<()> {
    sqlx::query(&format!(
        "INSERT INTO failure_taxonomies ({COLS}) \
         VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12)"
    ))
    .bind(t.id.clone())
    .bind(t.project_id.clone())
    .bind(t.name.clone())
    .bind(t.version as i32)
    .bind(t.status.as_str())
    .bind(serde_json::to_string(&t.modes)?)
    .bind(t.traces_read as i64)
    .bind(t.last_new_mode_at.map(|n| n as i64))
    .bind(t.proposed_by.clone())
    .bind(fmt_ts(t.created_at))
    .bind(t.frozen_at.map(fmt_ts))
    .bind(t.frozen_by.clone())
    .execute(pool)
    .await
    .map_err(|e| match &e {
        sqlx::Error::Database(db) if db.code().as_deref() == Some("23505") => {
            StoreError::Conflict(format!(
                "failure taxonomy '{}' v{} already exists",
                t.name, t.version
            ))
        }
        _ => pgerr(e),
    })?;
    Ok(())
}

pub(crate) async fn update_draft(pool: &PgPool, t: &FailureTaxonomy) -> Result<bool> {
    let done = sqlx::query(
        "UPDATE failure_taxonomies SET modes = $3, traces_read = $4, last_new_mode_at = $5, \
         proposed_by = $6 WHERE id = $1 AND project_id = $2 AND status = 'draft'",
    )
    .bind(t.id.clone())
    .bind(t.project_id.clone())
    .bind(serde_json::to_string(&t.modes)?)
    .bind(t.traces_read as i64)
    .bind(t.last_new_mode_at.map(|n| n as i64))
    .bind(t.proposed_by.clone())
    .execute(pool)
    .await
    .map_err(pgerr)?;
    Ok(done.rows_affected() == 1)
}

pub(crate) async fn freeze(
    pool: &PgPool,
    project: Option<&str>,
    id: &str,
    at: Timestamp,
    by: &str,
) -> Result<bool> {
    let done = sqlx::query(
        "UPDATE failure_taxonomies SET status = 'frozen', frozen_at = $3, frozen_by = $4 \
         WHERE id = $1 AND status = 'draft' AND ($2::text IS NULL OR project_id = $2)",
    )
    .bind(id.to_string())
    .bind(project.map(str::to_string))
    .bind(fmt_ts(at))
    .bind(by.to_string())
    .execute(pool)
    .await
    .map_err(pgerr)?;
    Ok(done.rows_affected() == 1)
}

pub(crate) async fn get(
    pool: &PgPool,
    project: Option<&str>,
    id: &str,
) -> Result<Option<FailureTaxonomy>> {
    let row = sqlx::query(&format!(
        "SELECT {COLS} FROM failure_taxonomies \
         WHERE id = $1 AND ($2::text IS NULL OR project_id = $2)"
    ))
    .bind(id.to_string())
    .bind(project.map(str::to_string))
    .fetch_optional(pool)
    .await
    .map_err(pgerr)?;
    row.as_ref().map(from_row).transpose()
}

/// By name, newest version first within a name.
pub(crate) async fn list(
    pool: &PgPool,
    project: Option<&str>,
    status: Option<TaxonomyStatus>,
) -> Result<Vec<FailureTaxonomy>> {
    let rows = sqlx::query(&format!(
        "SELECT {COLS} FROM failure_taxonomies \
         WHERE ($1::text IS NULL OR project_id = $1) AND ($2::text IS NULL OR status = $2) \
         ORDER BY project_id, name, version DESC"
    ))
    .bind(project.map(str::to_string))
    .bind(status.map(TaxonomyStatus::as_str))
    .fetch_all(pool)
    .await
    .map_err(pgerr)?;
    rows.iter().map(from_row).collect()
}

fn from_row(r: &PgRow) -> Result<FailureTaxonomy> {
    let text = |i: usize| -> Result<String> { r.try_get(i).map_err(pgerr) };
    let opt = |i: usize| -> Result<Option<String>> { r.try_get(i).map_err(pgerr) };
    Ok(FailureTaxonomy {
        id: text(0)?,
        project_id: text(1)?,
        name: text(2)?,
        version: r.try_get::<i32, _>(3).map_err(pgerr)?.max(0) as u32,
        // Strict: a status this build cannot read must not become an editable draft.
        status: parse_enum("failure_taxonomies.status", &text(4)?)?,
        modes: serde_json::from_str(&text(5)?)?,
        traces_read: r.try_get::<i64, _>(6).map_err(pgerr)?.max(0) as u32,
        last_new_mode_at: r
            .try_get::<Option<i64>, _>(7)
            .map_err(pgerr)?
            .map(|n| n.max(0) as u32),
        proposed_by: text(8)?,
        created_at: parse_ts(&text(9)?)?,
        frozen_at: opt(10)?.as_deref().map(parse_ts).transpose()?,
        frozen_by: opt(11)?,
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
        assert_eq!(names.len(), 12);
        for (i, want) in [
            (3, "version"),
            (4, "status"),
            (5, "modes"),
            (6, "traces_read"),
        ] {
            assert_eq!(names[i], want);
        }
        assert_eq!(&names[9..], ["created_at", "frozen_at", "frozen_by"]);
    }
}
