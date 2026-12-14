//! `Surface::Outcomes`: the outcome ledger (track residue, M32).
//!
//! The subject is two columns (`subject_kind`, `subject_id`), as on `labels`, so "every outcome on
//! this event" and "every outcome on this trace" are both index seeks. `value` is a JSON blob read
//! back whole and never filtered on: what it means is an outcome policy's business, not SQL's.

use rusqlite::{Connection, ErrorCode, Row};

use lighttrack_core::{Outcome, OutcomeFilter, OutcomeSignalCount, OutcomeSubject};

use crate::codec::{decode_event_cursor, fmt_ts, parse_ts};
use crate::{Result, StoreError};

const COLS: &str = "id, project_id, subject_kind, subject_id, signal, value, actor, source, \
     observed_at, created_at";

/// A duplicate id is a [`StoreError::Conflict`] (409), never an overwrite: the id is what makes a
/// re-delivered observation a replay instead of a second vote.
pub(super) fn insert(conn: &Connection, o: &Outcome) -> Result<()> {
    let value = match &o.value {
        Some(v) => Some(serde_json::to_string(v)?),
        None => None,
    };
    conn.execute(
        &format!("INSERT INTO outcomes ({COLS}) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)"),
        rusqlite::params![
            o.id,
            o.project_id,
            o.subject.kind(),
            o.subject.id(),
            o.signal,
            value,
            o.actor,
            o.source,
            fmt_ts(o.observed_at),
            fmt_ts(o.created_at),
        ],
    )
    .map_err(|e| match &e {
        rusqlite::Error::SqliteFailure(f, _) if f.code == ErrorCode::ConstraintViolation => {
            StoreError::Conflict(format!("outcome '{}' already exists", o.id))
        }
        _ => e.into(),
    })?;
    Ok(())
}

type Args = Vec<Box<dyn rusqlite::ToSql>>;

/// The predicates the listing and the count share, so the two can never disagree about which
/// rows a filter names. `project` is passed separately: the listing reads it from the filter, the
/// count from its scope.
fn narrow(sql: &mut String, args: &mut Args, project: Option<&str>, f: &OutcomeFilter) {
    let mut push = |sql: &mut String, clause: &str, v: String| {
        args.push(Box::new(v));
        sql.push_str(&clause.replace("{}", &format!("?{}", args.len())));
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

/// Newest-first by `observed_at`, keyset-paged on `(observed_at, id)` with the cursor codec the
/// event listing uses, so a page boundary inside a burst of same-instant outcomes neither skips
/// nor repeats one.
pub(super) fn list(conn: &Connection, f: &OutcomeFilter) -> Result<Vec<Outcome>> {
    let mut sql = format!("SELECT {COLS} FROM outcomes WHERE 1=1");
    let mut args: Args = Vec::new();
    narrow(&mut sql, &mut args, f.project.as_deref(), f);
    if let Some((ts, id)) = f.cursor.as_deref().and_then(decode_event_cursor) {
        args.push(Box::new(ts.clone()));
        let a = args.len();
        args.push(Box::new(ts));
        args.push(Box::new(id));
        sql.push_str(&format!(
            " AND (observed_at < ?{a} OR (observed_at = ?{} AND id < ?{}))",
            a + 1,
            a + 2
        ));
    }
    sql.push_str(&format!(
        " ORDER BY observed_at DESC, id DESC LIMIT {}",
        f.effective_limit()
    ));
    let mut stmt = conn.prepare(&sql)?;
    let refs: Vec<&dyn rusqlite::ToSql> = args.iter().map(|b| b.as_ref()).collect();
    let raws = stmt
        .query_map(refs.as_slice(), map_raw)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    raws.into_iter().filter_map(transpose_row).collect()
}

/// Outcomes per signal, largest first; ties in signal order so the answer is stable.
pub(super) fn count_by_signal(
    conn: &Connection,
    project: Option<&str>,
    f: &OutcomeFilter,
) -> Result<Vec<OutcomeSignalCount>> {
    let mut sql = String::from("SELECT signal, COUNT(*) FROM outcomes WHERE 1=1");
    let mut args: Args = Vec::new();
    narrow(&mut sql, &mut args, project, f);
    sql.push_str(" GROUP BY signal ORDER BY COUNT(*) DESC, signal ASC");
    let mut stmt = conn.prepare(&sql)?;
    let refs: Vec<&dyn rusqlite::ToSql> = args.iter().map(|b| b.as_ref()).collect();
    let rows = stmt
        .query_map(refs.as_slice(), |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows
        .into_iter()
        .map(|(signal, n)| OutcomeSignalCount {
            signal,
            count: n.max(0) as u64,
        })
        .collect())
}

type OutcomeRaw = (
    String,
    String,
    String,
    String,
    String,
    Option<String>,
    Option<String>,
    String,
    String,
    String,
);

fn map_raw(row: &Row) -> rusqlite::Result<OutcomeRaw> {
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

/// `None` for a subject kind this binary does not know — a newer writer's row (the reserved
/// `tool_call`, once it opens), skipped rather than misfiled as an event outcome.
fn transpose_row(r: OutcomeRaw) -> Option<Result<Outcome>> {
    let subject = OutcomeSubject::from_parts(&r.2, &r.3)?;
    Some(from_raw(r, subject))
}

fn from_raw(r: OutcomeRaw, subject: OutcomeSubject) -> Result<Outcome> {
    Ok(Outcome {
        id: r.0,
        project_id: r.1,
        subject,
        signal: r.4,
        // The value is the reference a policy compares against, so an unreadable one is an error
        // and not "no reference": a silently dropped reference would derive a different label.
        value: match r.5 {
            Some(s) => Some(serde_json::from_str(&s)?),
            None => None,
        },
        actor: r.6,
        source: r.7,
        observed_at: parse_ts(&r.8)?,
        created_at: parse_ts(&r.9)?,
    })
}
