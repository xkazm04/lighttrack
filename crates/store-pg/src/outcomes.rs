//! `Surface::Outcomes`: the outcome ledger (track residue, M32).
//!
//! The same statements as the SQLite backend, with `$n` binds. The subject is two columns
//! (`subject_kind`, `subject_id`), and `value` is JSON text read back whole and never filtered on.

use sqlx::postgres::{PgPool, PgRow};
use sqlx::Row;

use lighttrack_core::{Outcome, OutcomeFilter, OutcomeSignalCount, OutcomeSubject};
use lighttrack_store::codec::decode_event_cursor;
use lighttrack_store::{Result, StoreError};

use crate::util::{fmt_ts, parse_ts, pgerr};

const COLS: &str = "id, project_id, subject_kind, subject_id, signal, value, actor, source, \
     observed_at, created_at";

/// A duplicate id is a [`StoreError::Conflict`] (409), never an overwrite: the id is what makes a
/// re-delivered observation a replay instead of a second vote.
pub(crate) async fn insert(pool: &PgPool, o: &Outcome) -> Result<()> {
    let value = match &o.value {
        Some(v) => Some(serde_json::to_string(v)?),
        None => None,
    };
    sqlx::query(&format!(
        "INSERT INTO outcomes ({COLS}) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10)"
    ))
    .bind(o.id.clone())
    .bind(o.project_id.clone())
    .bind(o.subject.kind())
    .bind(o.subject.id().to_string())
    .bind(o.signal.clone())
    .bind(value)
    .bind(o.actor.clone())
    .bind(o.source.clone())
    .bind(fmt_ts(o.observed_at))
    .bind(fmt_ts(o.created_at))
    .execute(pool)
    .await
    .map_err(|e| match &e {
        sqlx::Error::Database(db) if db.code().as_deref() == Some("23505") => {
            StoreError::Conflict(format!("outcome '{}' already exists", o.id))
        }
        _ => pgerr(e),
    })?;
    Ok(())
}

/// The predicates the listing and the count share, so the two can never disagree about which rows
/// a filter names. `project` is passed separately: the listing reads it from the filter, the count
/// from its scope.
fn narrow(sql: &mut String, binds: &mut Vec<String>, project: Option<&str>, f: &OutcomeFilter) {
    let mut push = |sql: &mut String, clause: &str, v: String| {
        binds.push(v);
        sql.push_str(&clause.replace("{}", &format!("${}", binds.len())));
    };
    if let Some(p) = project {
        push(sql, " AND project_id = {}", p.to_string());
    }
    if let Some(s) = &f.subject {
        push(sql, " AND subject_kind = {}", s.kind().to_string());
        push(sql, " AND subject_id = {}", s.id().to_string());
    }
    if let Some(s) = &f.signal {
        push(sql, " AND signal = {}", s.clone());
    }
    if let Some(t) = f.since {
        push(sql, " AND observed_at >= {}", fmt_ts(t));
    }
    if let Some(t) = f.until {
        push(sql, " AND observed_at < {}", fmt_ts(t));
    }
}

/// Newest-first by `observed_at`, keyset-paged on `(observed_at, id)`.
pub(crate) async fn list(pool: &PgPool, f: &OutcomeFilter) -> Result<Vec<Outcome>> {
    let mut sql = format!("SELECT {COLS} FROM outcomes WHERE 1=1");
    let mut binds: Vec<String> = Vec::new();
    narrow(&mut sql, &mut binds, f.project.as_deref(), f);
    if let Some((ts, id)) = f.cursor.as_deref().and_then(decode_event_cursor) {
        binds.push(ts.clone());
        let a = binds.len();
        binds.push(ts);
        binds.push(id);
        sql.push_str(&format!(
            " AND (observed_at < ${a} OR (observed_at = ${} AND id < ${}))",
            a + 1,
            a + 2
        ));
    }
    sql.push_str(&format!(
        " ORDER BY observed_at DESC, id DESC LIMIT {}",
        f.effective_limit()
    ));
    let mut q = sqlx::query(&sql);
    for b in binds {
        q = q.bind(b);
    }
    let rows = q.fetch_all(pool).await.map_err(pgerr)?;
    rows.iter().filter_map(transpose_row).collect()
}

/// Outcomes per signal, largest first; ties in signal order so the answer is stable.
pub(crate) async fn count_by_signal(
    pool: &PgPool,
    project: Option<&str>,
    f: &OutcomeFilter,
) -> Result<Vec<OutcomeSignalCount>> {
    let mut sql = String::from("SELECT signal, COUNT(*) FROM outcomes WHERE 1=1");
    let mut binds: Vec<String> = Vec::new();
    narrow(&mut sql, &mut binds, project, f);
    sql.push_str(" GROUP BY signal ORDER BY COUNT(*) DESC, signal ASC");
    let mut q = sqlx::query(&sql);
    for b in binds {
        q = q.bind(b);
    }
    let rows = q.fetch_all(pool).await.map_err(pgerr)?;
    rows.iter()
        .map(|row| {
            let n: i64 = row.try_get(1).map_err(pgerr)?;
            Ok(OutcomeSignalCount {
                signal: row.try_get(0).map_err(pgerr)?,
                count: n.max(0) as u64,
            })
        })
        .collect()
}

/// `None` for a subject kind this binary does not know — a newer writer's row (the reserved
/// `tool_call`, once it opens), skipped rather than misfiled as an event outcome.
fn transpose_row(row: &PgRow) -> Option<Result<Outcome>> {
    let kind: String = row.try_get(2).ok()?;
    let id: String = row.try_get(3).ok()?;
    let subject = OutcomeSubject::from_parts(&kind, &id)?;
    Some(from_row(row, subject))
}

fn from_row(row: &PgRow, subject: OutcomeSubject) -> Result<Outcome> {
    let value: Option<String> = row.try_get(5).map_err(pgerr)?;
    let observed_at: String = row.try_get(8).map_err(pgerr)?;
    let created_at: String = row.try_get(9).map_err(pgerr)?;
    Ok(Outcome {
        id: row.try_get(0).map_err(pgerr)?,
        project_id: row.try_get(1).map_err(pgerr)?,
        subject,
        signal: row.try_get(4).map_err(pgerr)?,
        // The value is the reference a policy compares against, so an unreadable one is an error
        // and not "no reference": a silently dropped reference would derive a different label.
        value: match value {
            Some(s) => Some(serde_json::from_str(&s)?),
            None => None,
        },
        actor: row.try_get(6).map_err(pgerr)?,
        source: row.try_get(7).map_err(pgerr)?,
        observed_at: parse_ts(&observed_at)?,
        created_at: parse_ts(&created_at)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::util::select_list_names;

    /// `from_row` reads by position, so the `COLS` order is load-bearing: a column inserted in the
    /// middle would silently shift every read one to the left.
    #[test]
    fn the_select_list_matches_the_positional_reads() {
        assert_eq!(
            select_list_names(COLS),
            vec![
                "id",
                "project_id",
                "subject_kind",
                "subject_id",
                "signal",
                "value",
                "actor",
                "source",
                "observed_at",
                "created_at"
            ]
        );
    }

    /// The shared predicate numbers its binds in the order it pushes them; the keyset clause in
    /// `list` continues from there. A miscount would bind a timestamp where an id belongs.
    #[test]
    fn the_shared_predicate_numbers_its_binds_in_push_order() {
        let f = OutcomeFilter {
            subject: Some(OutcomeSubject::Trace("t1".into())),
            signal: Some("thumb".into()),
            ..Default::default()
        };
        let (mut sql, mut binds) = (String::new(), Vec::new());
        narrow(&mut sql, &mut binds, Some("p1"), &f);
        assert_eq!(
            sql,
            " AND project_id = $1 AND subject_kind = $2 AND subject_id = $3 AND signal = $4"
        );
        assert_eq!(binds, vec!["p1", "trace", "t1", "thumb"]);
    }
}
