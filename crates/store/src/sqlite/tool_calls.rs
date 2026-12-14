//! `tool_calls`: observed MCP tool calls. Insert, keyset listing, per-tool stats, a trace's calls.

use rusqlite::{params, params_from_iter, types::Value as Sql, Connection, ErrorCode, Row};

use lighttrack_core::{ToolCall, ToolCallSample, ToolCallStats, ToolCallStatus};

use crate::codec::{decode_event_cursor, encode_event_cursor, fmt_ts, parse_ts};
use crate::{Result, StoreError, ToolCallFilter, ToolCallPage, MAX_TOOL_CALL_PAGE};

const COLS: &str = "id, project_id, trace_id, span_id, parent_span_id, ts, received_at, \
    latency_ms, server, tool, mcp_method, protocol_version, transport, status, error_type, \
    arguments, result, source, api_key_id, metadata";

/// Insert each call; a duplicate id is that item's `Conflict`. One transaction for the batch, so
/// an export of many spans is one fsync rather than one per span.
pub(super) fn insert(conn: &Connection, calls: &[ToolCall]) -> Vec<Result<()>> {
    let tx = match conn.unchecked_transaction() {
        Ok(tx) => tx,
        Err(e) => {
            let msg = e.to_string();
            return calls
                .iter()
                .map(|_| Err(StoreError::Other(msg.clone())))
                .collect();
        }
    };
    let out: Vec<Result<()>> = calls.iter().map(|c| insert_one(&tx, c)).collect();
    match tx.commit() {
        Ok(()) => out,
        Err(e) => {
            let msg = e.to_string();
            calls
                .iter()
                .map(|_| Err(StoreError::Other(msg.clone())))
                .collect()
        }
    }
}

fn insert_one(conn: &Connection, c: &ToolCall) -> Result<()> {
    let json = |v: &Option<serde_json::Value>| -> Result<Option<String>> {
        Ok(match v {
            Some(v) => Some(serde_json::to_string(v)?),
            None => None,
        })
    };
    conn.execute(
        &format!(
            "INSERT INTO tool_calls ({COLS}) VALUES \
             (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20)"
        ),
        params![
            c.id,
            c.project_id,
            c.trace_id,
            c.span_id,
            c.parent_span_id,
            fmt_ts(c.ts),
            fmt_ts(c.received_at),
            c.latency_ms.map(|v| v as i64),
            c.server,
            c.tool,
            c.mcp_method,
            c.protocol_version,
            c.transport,
            c.status.as_str(),
            c.error_type,
            json(&c.arguments)?,
            json(&c.result)?,
            c.source,
            c.api_key_id,
            serde_json::to_string(&c.metadata)?,
        ],
    )
    .map_err(|e| match &e {
        rusqlite::Error::SqliteFailure(f, _) if f.code == ErrorCode::ConstraintViolation => {
            StoreError::Conflict(format!("tool call '{}' already exists", c.id))
        }
        _ => e.into(),
    })?;
    Ok(())
}

/// `WHERE` predicates shared by the listing and the stats read; every value is bound.
fn predicates(project: Option<&str>, f: &ToolCallFilter, listing: bool) -> (String, Vec<Sql>) {
    let mut sql = String::from(" WHERE 1=1");
    let mut args: Vec<Sql> = Vec::new();
    let mut push = |clause: &str, v: Sql| {
        args.push(v);
        sql.push_str(&format!(" AND {clause} ?{}", args.len()));
    };
    if let Some(p) = project {
        push("project_id =", Sql::Text(p.into()));
    }
    if let Some(s) = &f.server {
        push("server =", Sql::Text(s.clone()));
    }
    if let Some(t) = &f.tool {
        push("tool =", Sql::Text(t.clone()));
    }
    if let Some(s) = f.since {
        push("ts >=", Sql::Text(fmt_ts(s)));
    }
    if let Some(u) = f.until {
        push("ts <", Sql::Text(fmt_ts(u)));
    }
    if listing {
        if let Some(s) = &f.status {
            push("status =", Sql::Text(s.clone()));
        }
        if let Some(t) = &f.trace_id {
            push("trace_id =", Sql::Text(t.clone()));
        }
    }
    (sql, args)
}

pub(super) fn list(
    conn: &Connection,
    project: Option<&str>,
    f: &ToolCallFilter,
    limit: usize,
) -> Result<ToolCallPage> {
    let limit = limit.clamp(1, MAX_TOOL_CALL_PAGE);
    let (mut sql, mut args) = predicates(project, f, true);
    if let Some(cursor) = &f.cursor {
        let (cts, cid) = decode_event_cursor(cursor)
            .ok_or_else(|| StoreError::Other(format!("invalid cursor {cursor:?}")))?;
        args.push(Sql::Text(cts));
        args.push(Sql::Text(cid));
        let (a, b) = (args.len() - 1, args.len());
        sql.push_str(&format!(" AND (ts < ?{a} OR (ts = ?{a} AND id < ?{b}))"));
    }
    args.push(Sql::Integer(limit as i64 + 1));
    let q = format!(
        "SELECT {COLS} FROM tool_calls{sql} ORDER BY ts DESC, id DESC LIMIT ?{}",
        args.len()
    );
    let mut stmt = conn.prepare(&q)?;
    let mut calls = stmt
        .query_map(params_from_iter(args), map_row)?
        .collect::<rusqlite::Result<Vec<_>>>()?
        .into_iter()
        .collect::<Result<Vec<ToolCall>>>()?;
    let next_cursor = if calls.len() > limit {
        calls.truncate(limit);
        calls
            .last()
            .map(|c| encode_event_cursor(&fmt_ts(c.ts), &c.id))
    } else {
        None
    };
    Ok(ToolCallPage { calls, next_cursor })
}

pub(super) fn stats(
    conn: &Connection,
    project: Option<&str>,
    f: &ToolCallFilter,
) -> Result<Vec<ToolCallStats>> {
    let (sql, args) = predicates(project, f, false);
    let mut stmt = conn.prepare(&format!(
        "SELECT server, tool, status, latency_ms, ts FROM tool_calls{sql}"
    ))?;
    let raws = stmt
        .query_map(params_from_iter(args), |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, Option<i64>>(3)?,
                r.get::<_, String>(4)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut rows: Vec<ToolCallSample> = Vec::with_capacity(raws.len());
    for (server, tool, status, latency, ts) in raws {
        rows.push((
            server,
            tool,
            parse_status(&status)?,
            latency.map(|v| v.max(0) as u64),
            parse_ts(&ts)?,
        ));
    }
    Ok(ToolCallStats::aggregate(rows))
}

pub(super) fn for_trace(
    conn: &Connection,
    project: Option<&str>,
    trace_id: &str,
) -> Result<Vec<ToolCall>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {COLS} FROM tool_calls WHERE trace_id = ?1 AND (?2 IS NULL OR project_id = ?2) \
         ORDER BY ts ASC, id ASC"
    ))?;
    let rows = stmt
        .query_map(params![trace_id, project], map_row)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    rows.into_iter().collect()
}

fn parse_status(s: &str) -> Result<ToolCallStatus> {
    ToolCallStatus::parse(s).ok_or_else(|| StoreError::Other(format!("bad tool call status {s:?}")))
}

/// Decode one row; a bad stored value is this row's error, surfaced after the query finishes.
fn map_row(r: &Row) -> rusqlite::Result<Result<ToolCall>> {
    let text = |i: usize| r.get::<_, Option<String>>(i);
    let (arguments, result, metadata) = (text(15)?, text(16)?, r.get::<_, String>(19)?);
    let (ts, received_at, status) = (
        r.get::<_, String>(5)?,
        r.get::<_, String>(6)?,
        r.get::<_, String>(13)?,
    );
    let base = (
        r.get::<_, String>(0)?,
        r.get::<_, String>(1)?,
        text(2)?,
        text(3)?,
        text(4)?,
        r.get::<_, Option<i64>>(7)?,
        r.get::<_, String>(8)?,
        r.get::<_, String>(9)?,
        (text(10)?, text(11)?, text(12)?, text(14)?),
        r.get::<_, String>(17)?,
        text(18)?,
    );
    Ok((|| {
        let parse_json = |s: Option<String>| -> Result<Option<serde_json::Value>> {
            Ok(match s {
                Some(s) => Some(serde_json::from_str(&s)?),
                None => None,
            })
        };
        let (mcp_method, protocol_version, transport, error_type) = base.8;
        Ok(ToolCall {
            id: base.0,
            project_id: base.1,
            trace_id: base.2,
            span_id: base.3,
            parent_span_id: base.4,
            ts: parse_ts(&ts)?,
            received_at: parse_ts(&received_at)?,
            latency_ms: base.5.map(|v| v.max(0) as u64),
            server: base.6,
            tool: base.7,
            mcp_method,
            protocol_version,
            transport,
            status: parse_status(&status)?,
            error_type,
            arguments: parse_json(arguments)?,
            result: parse_json(result)?,
            source: base.9,
            api_key_id: base.10,
            metadata: serde_json::from_str(&metadata)?,
        })
    })())
}
