//! Rubrics (weighted, anchored dimensions).

use rusqlite::{params, Connection, OptionalExtension, Row};

use lighttrack_core::Rubric;

use crate::codec::{fmt_ts, parse_ts};
use crate::Result;

const COLS: &str =
    "id, project_id, name, dimensions, threshold, created_at, version, supersedes, context, \
     hide_expected";

pub(super) fn create(conn: &Connection, r: &Rubric) -> Result<()> {
    let dims = serde_json::to_string(&r.dimensions)?;
    conn.execute(
        "INSERT INTO rubrics \
         (id, project_id, name, dimensions, threshold, created_at, version, supersedes, context, \
          hide_expected) \
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
        params![
            r.id,
            r.project_id,
            r.name,
            dims,
            r.threshold,
            fmt_ts(r.created_at),
            r.version as i64,
            r.supersedes,
            r.context,
            r.hide_expected as i64,
        ],
    )?;
    Ok(())
}

pub(super) fn get(conn: &Connection, project: Option<&str>, id: &str) -> Result<Option<Rubric>> {
    let sql = format!(
        "SELECT {COLS} FROM rubrics WHERE id = ?1{}",
        super::scope_and(2)
    );
    let mut stmt = conn.prepare(&sql)?;
    let raw = stmt.query_row(params![id, project], map_raw).optional()?;
    raw.map(from_raw).transpose()
}

pub(super) fn list(conn: &Connection, project: &str) -> Result<Vec<Rubric>> {
    let sql = format!("SELECT {COLS} FROM rubrics WHERE project_id = ?1 ORDER BY created_at DESC");
    let mut stmt = conn.prepare(&sql)?;
    let raws = stmt
        .query_map(params![project], map_raw)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    raws.into_iter().map(from_raw).collect()
}

type RubricRaw = (
    String,
    String,
    String,
    String,
    f64,
    String,
    Option<i64>,
    Option<String>,
    Option<String>,
    Option<i64>,
);

fn map_raw(row: &Row) -> rusqlite::Result<RubricRaw> {
    Ok((
        row.get(0)?,
        row.get(1)?,
        row.get(2)?,
        row.get(3)?,
        row.get(4)?,
        row.get(5)?,
        row.get(6)?,
        row.get(7)?,
        row.get(8)?,
        row.get(9)?,
    ))
}

fn from_raw(r: RubricRaw) -> Result<Rubric> {
    Ok(Rubric {
        id: r.0,
        project_id: r.1,
        name: r.2,
        dimensions: serde_json::from_str(&r.3)?,
        threshold: r.4,
        created_at: parse_ts(&r.5)?,
        // A row written before versioning is generation 1 — the same reading `Rubric`'s serde
        // default takes, so a stored rubric and a posted one agree.
        version: r.6.unwrap_or(1).max(1) as u32,
        supersedes: r.7,
        context: r.8,
        // NULL on every row written before the column: the judge was shown the expected answer.
        hide_expected: r.9.unwrap_or(0) != 0,
    })
}

#[cfg(test)]
mod cols_tests {
    use super::*;

    #[test]
    fn cols_match_the_schema_model() {
        use crate::schema::{tables, Dialect};
        assert_eq!(COLS, tables::RUBRICS.select_list(Dialect::Sqlite));
    }

    /// A row stored before the column existed was judged with the expected answer shown, so it must
    /// keep reading that way after the migration.
    #[test]
    fn a_rubric_stored_before_hide_expected_reads_false() {
        use crate::Store;
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("old.db");
        let c = Connection::open(&path).expect("fixture db");
        c.execute_batch(
            "CREATE TABLE rubrics (id TEXT PRIMARY KEY, project_id TEXT NOT NULL, \
             name TEXT NOT NULL, dimensions TEXT NOT NULL, threshold REAL NOT NULL DEFAULT 0.7, \
             created_at TEXT NOT NULL);
             INSERT INTO rubrics VALUES \
             ('r1', 'p1', 'old', '[]', 0.7, '2026-01-01T00:00:00.000000000Z');",
        )
        .expect("old schema");
        drop(c);

        let store = crate::sqlite::SqliteStore::open(&path).expect("open migrates");
        let r = store
            .get_rubric(crate::Scope::Operator, "r1")
            .expect("read")
            .expect("still there");
        assert!(!r.hide_expected);
    }
}
