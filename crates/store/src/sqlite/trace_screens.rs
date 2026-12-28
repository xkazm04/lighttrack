//! `Surface::FailureModes`: one screener's look at one trace (M34).

use rusqlite::{params, params_from_iter, types::Value as Sql, Connection, Row};

use lighttrack_core::TraceScreen;

use crate::codec::{decode_event_cursor, fmt_ts, parse_enum, parse_ts};
use crate::{Result, TraceScreenFilter};

const COLS: &str = "id, project_id, trace_id, screener, suspicion, signals, evidence_digest, \
     admitted_by, cost_usd, created_at";

/// All or none. The stored id survives a replacement, so a row somebody already cited keeps
/// answering to it.
pub(super) fn upsert(conn: &Connection, screens: &[TraceScreen]) -> Result<Vec<String>> {
    let tx = conn.unchecked_transaction()?;
    let mut ids = Vec::with_capacity(screens.len());
    {
        let mut stmt = tx.prepare(&format!(
            "INSERT INTO trace_screens ({COLS}) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10) \
             ON CONFLICT (project_id, trace_id, screener, evidence_digest) DO UPDATE SET \
             suspicion = excluded.suspicion, signals = excluded.signals, \
             admitted_by = excluded.admitted_by, cost_usd = excluded.cost_usd, \
             created_at = excluded.created_at RETURNING id"
        ))?;
        for s in screens {
            ids.push(stmt.query_row(
                params![
                    s.id,
                    s.project_id,
                    s.trace_id,
                    s.screener,
                    s.suspicion,
                    serde_json::to_string(&s.signals)?,
                    s.evidence_digest,
                    s.admitted_by.map(|a| a.as_str()),
                    s.cost_usd,
                    fmt_ts(s.created_at),
                ],
                |r| r.get(0),
            )?);
        }
    }
    tx.commit()?;
    Ok(ids)
}

pub(super) fn list(conn: &Connection, f: &TraceScreenFilter) -> Result<Vec<TraceScreen>> {
    let mut sql = format!("SELECT {COLS} FROM trace_screens WHERE 1=1");
    let mut args: Vec<Sql> = Vec::new();
    let equals = [
        ("project_id", f.project.clone()),
        ("trace_id", f.trace_id.clone()),
        ("screener", f.screener.clone()),
        ("admitted_by", f.admitted_by.map(|a| a.as_str().to_string())),
    ];
    for (col, v) in equals {
        if let Some(v) = v {
            args.push(v.into());
            sql.push_str(&format!(" AND {col} = ?{}", args.len()));
        }
    }
    newest_first(
        &mut sql,
        &mut args,
        f.cursor.as_deref(),
        f.effective_limit(),
    );
    let mut stmt = conn.prepare(&sql)?;
    let raws = stmt
        .query_map(params_from_iter(args), map_raw)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    raws.into_iter().map(from_raw).collect()
}

/// The keyset clause, order and page bound the two M34 listings share, over `(created_at, id)`.
pub(super) fn newest_first(
    sql: &mut String,
    args: &mut Vec<Sql>,
    cursor: Option<&str>,
    limit: usize,
) {
    if let Some((ts, id)) = cursor.and_then(decode_event_cursor) {
        args.push(ts.into());
        let t = args.len();
        args.push(id.into());
        sql.push_str(&format!(
            " AND (created_at < ?{t} OR (created_at = ?{t} AND id < ?{}))",
            t + 1
        ));
    }
    sql.push_str(&format!(" ORDER BY created_at DESC, id DESC LIMIT {limit}"));
}

struct Raw {
    head: (String, String, String, String, f64),
    json: (String, String),
    tail: (Option<String>, Option<f64>, String),
}

fn map_raw(r: &Row) -> rusqlite::Result<Raw> {
    Ok(Raw {
        head: (r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?),
        json: (r.get(5)?, r.get(6)?),
        tail: (r.get(7)?, r.get(8)?, r.get(9)?),
    })
}

fn from_raw(r: Raw) -> Result<TraceScreen> {
    Ok(TraceScreen {
        id: r.head.0,
        project_id: r.head.1,
        trace_id: r.head.2,
        screener: r.head.3,
        suspicion: r.head.4,
        signals: serde_json::from_str(&r.json.0)?,
        evidence_digest: r.json.1,
        admitted_by: r
            .tail
            .0
            .as_deref()
            .map(|s| parse_enum("trace_screens.admitted_by", s))
            .transpose()?,
        cost_usd: r.tail.1,
        created_at: parse_ts(&r.tail.2)?,
    })
}
