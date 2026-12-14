//! `Surface::Outcomes`: outcome policies (track residue, M32) — what a project's signals mean.
//!
//! The same statements as the SQLite backend, with `$n` binds. Append-only and versioned: there
//! is no update here, because a derived label names the policy version that produced it.

use sqlx::postgres::{PgPool, PgRow};
use sqlx::Row;

use lighttrack_core::{OutcomePolicy, PolicyRule};
use lighttrack_store::{Result, StoreError};

use crate::util::{fmt_ts, parse_ts, pgerr};

const COLS: &str = "project_id, name, version, rule, created_at";

/// A taken `(project, name, version)` is a [`StoreError::Conflict`], never an overwrite.
pub(crate) async fn put(pool: &PgPool, p: &OutcomePolicy) -> Result<()> {
    sqlx::query(&format!(
        "INSERT INTO outcome_policies ({COLS}) VALUES ($1,$2,$3,$4,$5)"
    ))
    .bind(p.project_id.clone())
    .bind(p.name.clone())
    .bind(p.version as i32)
    .bind(serde_json::to_string(&p.rule)?)
    .bind(fmt_ts(p.created_at))
    .execute(pool)
    .await
    .map_err(|e| match &e {
        sqlx::Error::Database(db) if db.code().as_deref() == Some("23505") => StoreError::Conflict(
            format!("outcome policy '{}' v{} already exists", p.name, p.version),
        ),
        _ => pgerr(e),
    })?;
    Ok(())
}

/// One version; `None` is the newest.
pub(crate) async fn get(
    pool: &PgPool,
    project: &str,
    name: &str,
    version: Option<u32>,
) -> Result<Option<OutcomePolicy>> {
    let row = match version {
        Some(v) => {
            sqlx::query(&format!(
                "SELECT {COLS} FROM outcome_policies \
                 WHERE project_id = $1 AND name = $2 AND version = $3"
            ))
            .bind(project.to_string())
            .bind(name.to_string())
            .bind(v as i32)
            .fetch_optional(pool)
            .await
        }
        None => {
            sqlx::query(&format!(
                "SELECT {COLS} FROM outcome_policies WHERE project_id = $1 AND name = $2 \
                 ORDER BY version DESC LIMIT 1"
            ))
            .bind(project.to_string())
            .bind(name.to_string())
            .fetch_optional(pool)
            .await
        }
    }
    .map_err(pgerr)?;
    row.as_ref().map(from_row).transpose()
}

/// By name, newest version first within a name.
pub(crate) async fn list(pool: &PgPool, project: Option<&str>) -> Result<Vec<OutcomePolicy>> {
    let order = "ORDER BY project_id, name, version DESC";
    let rows = match project {
        Some(p) => {
            sqlx::query(&format!(
                "SELECT {COLS} FROM outcome_policies WHERE project_id = $1 {order}"
            ))
            .bind(p.to_string())
            .fetch_all(pool)
            .await
        }
        None => {
            sqlx::query(&format!("SELECT {COLS} FROM outcome_policies {order}"))
                .fetch_all(pool)
                .await
        }
    }
    .map_err(pgerr)?;
    rows.iter().map(from_row).collect()
}

fn from_row(row: &PgRow) -> Result<OutcomePolicy> {
    let rule: String = row.try_get(3).map_err(pgerr)?;
    let created_at: String = row.try_get(4).map_err(pgerr)?;
    Ok(OutcomePolicy {
        project_id: row.try_get(0).map_err(pgerr)?,
        name: row.try_get(1).map_err(pgerr)?,
        version: row.try_get::<i32, _>(2).map_err(pgerr)?.max(0) as u32,
        // A rule that no longer parses is an error, not an empty rule (see the SQLite backend).
        rule: serde_json::from_str::<PolicyRule>(&rule)?,
        created_at: parse_ts(&created_at)?,
    })
}
