//! The use-case registry over the `use_cases` table, and the observed-name read over `events`.
//!
//! Mirrors `lighttrack-store`'s SQLite module method for method. Not a foreign key on `events`:
//! an unregistered call site is a report (shadow usage), never a refusal.

use sqlx::postgres::PgRow;
use sqlx::{PgPool, Row};

use lighttrack_core::{UseCase, UseCaseKind, UseCaseStatus};
use lighttrack_store::Result;

use crate::util::{fmt_ts, parse_ts, pgerr};

const COLS: &str = "id, project_id, key, name, description, kind, status, component, \
                    expected_models, owner, created_at, updated_at";

/// Create or replace by `(project_id, key)`: `key`, not `id`, is the identity an operator and an
/// SDK think in, so registering twice is a correction rather than a 409. `id` and `created_at`
/// of the first registration survive.
pub(crate) async fn upsert(pool: &PgPool, u: &UseCase) -> Result<()> {
    sqlx::query(
        "INSERT INTO use_cases (id, project_id, key, name, description, kind, status, component, \
          expected_models, owner, created_at, updated_at) \
         VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12) \
         ON CONFLICT (project_id, key) DO UPDATE SET \
          name = EXCLUDED.name, description = EXCLUDED.description, kind = EXCLUDED.kind, \
          status = EXCLUDED.status, component = EXCLUDED.component, \
          expected_models = EXCLUDED.expected_models, owner = EXCLUDED.owner, \
          updated_at = EXCLUDED.updated_at",
    )
    .bind(u.id.clone())
    .bind(u.project_id.clone())
    .bind(u.key.clone())
    .bind(u.name.clone())
    .bind(u.description.clone())
    .bind(u.kind.as_str())
    .bind(u.status.as_str())
    .bind(u.component.clone())
    .bind(serde_json::to_string(&u.expected_models)?)
    .bind(u.owner.clone())
    .bind(fmt_ts(u.created_at))
    .bind(fmt_ts(u.updated_at))
    .execute(pool)
    .await
    .map_err(pgerr)?;
    Ok(())
}

pub(crate) async fn get(pool: &PgPool, project: &str, key: &str) -> Result<Option<UseCase>> {
    let sql = format!("SELECT {COLS} FROM use_cases WHERE project_id = $1 AND key = $2");
    let row = sqlx::query(&sql)
        .bind(project.to_string())
        .bind(key.to_string())
        .fetch_optional(pool)
        .await
        .map_err(pgerr)?;
    row.as_ref().map(from_row).transpose()
}

pub(crate) async fn list(pool: &PgPool, project: &str) -> Result<Vec<UseCase>> {
    let sql = format!("SELECT {COLS} FROM use_cases WHERE project_id = $1 ORDER BY key");
    let rows = sqlx::query(&sql)
        .bind(project.to_string())
        .fetch_all(pool)
        .await
        .map_err(pgerr)?;
    rows.iter().map(from_row).collect()
}

pub(crate) async fn delete(pool: &PgPool, project: &str, key: &str) -> Result<bool> {
    let res = sqlx::query("DELETE FROM use_cases WHERE project_id = $1 AND key = $2")
        .bind(project.to_string())
        .bind(key.to_string())
        .execute(pool)
        .await
        .map_err(pgerr)?;
    Ok(res.rows_affected() > 0)
}

/// Every distinct `events.name` with its call count and the models seen under it. Events with no
/// name are counted under the empty key, not dropped: an uninstrumented project must not look
/// complete.
pub(crate) async fn observed(
    pool: &PgPool,
    project: &str,
    since: Option<&str>,
) -> Result<Vec<(String, u64, Vec<String>)>> {
    let rows = sqlx::query(
        "SELECT COALESCE(name, '') AS n, COUNT(*) AS c, \
         COALESCE(STRING_AGG(DISTINCT model, ','), '') AS models \
         FROM events WHERE project_id = $1 AND ($2::text IS NULL OR ts >= $2) \
         GROUP BY n ORDER BY c DESC, n",
    )
    .bind(project.to_string())
    .bind(since.map(str::to_string))
    .fetch_all(pool)
    .await
    .map_err(pgerr)?;
    rows.iter()
        .map(|r| {
            let n: String = r.try_get("n").map_err(pgerr)?;
            let c: i64 = r.try_get("c").map_err(pgerr)?;
            let models: String = r.try_get("models").map_err(pgerr)?;
            Ok((
                n,
                c.max(0) as u64,
                models
                    .split(',')
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .collect(),
            ))
        })
        .collect()
}

fn from_row(r: &PgRow) -> Result<UseCase> {
    let kind: String = r.try_get("kind").map_err(pgerr)?;
    let status: String = r.try_get("status").map_err(pgerr)?;
    let models: Option<String> = r.try_get("expected_models").map_err(pgerr)?;
    let created: String = r.try_get("created_at").map_err(pgerr)?;
    let updated: String = r.try_get("updated_at").map_err(pgerr)?;
    Ok(UseCase {
        id: r.try_get("id").map_err(pgerr)?,
        project_id: r.try_get("project_id").map_err(pgerr)?,
        key: r.try_get("key").map_err(pgerr)?,
        name: r.try_get("name").map_err(pgerr)?,
        description: r.try_get("description").map_err(pgerr)?,
        // A value outside the vocabulary degrades rather than failing the read: a row written by
        // a newer build must not make the registry unlistable on an older one.
        kind: serde_json::from_value(serde_json::Value::String(kind)).unwrap_or(UseCaseKind::Other),
        status: serde_json::from_value(serde_json::Value::String(status))
            .unwrap_or(UseCaseStatus::Active),
        component: r.try_get("component").map_err(pgerr)?,
        expected_models: models
            .and_then(|m| serde_json::from_str(&m).ok())
            .unwrap_or_default(),
        owner: r.try_get("owner").map_err(pgerr)?,
        created_at: parse_ts(&created)?,
        updated_at: parse_ts(&updated)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::util::select_list_names;

    /// `from_row` reads by name, so a column dropped from `COLS` would fail only against a live
    /// database; pin the list here.
    #[test]
    fn cols_name_every_column_from_row_reads() {
        let names = select_list_names(COLS);
        for want in [
            "id",
            "project_id",
            "key",
            "name",
            "description",
            "kind",
            "status",
            "component",
            "expected_models",
            "owner",
            "created_at",
            "updated_at",
        ] {
            assert!(names.iter().any(|n| n == want), "{want} missing from COLS");
        }
    }
}
