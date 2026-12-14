//! `tool_calls`: observed MCP tool calls, the same four reads and writes as the SQLite backend.
//!
//! JSON columns are TEXT (the schema model's `Json` kind), so a call reads back byte-for-byte what
//! was stored. Stats scan the same `(server, tool, status, latency_ms, ts)` tuple as SQLite and
//! aggregate it with [`ToolCallStats::aggregate`], so the two backends cannot disagree on a
//! percentile rule.

use sqlx::postgres::{PgPool, PgRow};
use sqlx::Row;

use lighttrack_core::{ToolCall, ToolCallSample, ToolCallStats, ToolCallStatus};
use lighttrack_store::codec::{decode_event_cursor, encode_event_cursor};
use lighttrack_store::{Result, StoreError, ToolCallFilter, ToolCallPage, MAX_TOOL_CALL_PAGE};

use crate::util::{fmt_ts, parse_ts, pgerr};

const COLS: &str = "id, project_id, trace_id, span_id, parent_span_id, ts, received_at, \
    latency_ms, server, tool, mcp_method, protocol_version, transport, status, error_type, \
    arguments, result, source, api_key_id, metadata";

/// Insert each call. `ON CONFLICT DO NOTHING` keeps a duplicate from aborting anything: a row that
/// was not written is that item's `Conflict`, exactly as on SQLite.
pub(crate) async fn insert(pool: &PgPool, calls: &[ToolCall]) -> Vec<Result<()>> {
    let mut out = Vec::with_capacity(calls.len());
    for c in calls {
        out.push(insert_one(pool, c).await);
    }
    out
}

async fn insert_one(pool: &PgPool, c: &ToolCall) -> Result<()> {
    let json = |v: &Option<serde_json::Value>| -> Result<Option<String>> {
        Ok(match v {
            Some(v) => Some(serde_json::to_string(v)?),
            None => None,
        })
    };
    let done = sqlx::query(&format!(
        "INSERT INTO tool_calls ({COLS}) VALUES \
         ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17,$18,$19,$20) \
         ON CONFLICT (id) DO NOTHING"
    ))
    .bind(c.id.clone())
    .bind(c.project_id.clone())
    .bind(c.trace_id.clone())
    .bind(c.span_id.clone())
    .bind(c.parent_span_id.clone())
    .bind(fmt_ts(c.ts))
    .bind(fmt_ts(c.received_at))
    .bind(c.latency_ms.map(|v| v as i64))
    .bind(c.server.clone())
    .bind(c.tool.clone())
    .bind(c.mcp_method.clone())
    .bind(c.protocol_version.clone())
    .bind(c.transport.clone())
    .bind(c.status.as_str())
    .bind(c.error_type.clone())
    .bind(json(&c.arguments)?)
    .bind(json(&c.result)?)
    .bind(c.source.clone())
    .bind(c.api_key_id.clone())
    .bind(serde_json::to_string(&c.metadata)?)
    .execute(pool)
    .await
    .map_err(pgerr)?;
    if done.rows_affected() == 0 {
        return Err(StoreError::Conflict(format!(
            "tool call '{}' already exists",
            c.id
        )));
    }
    Ok(())
}

/// `WHERE` predicates shared by the listing and the stats read; every value is a bound parameter.
fn predicates(project: Option<&str>, f: &ToolCallFilter, listing: bool) -> (String, Vec<String>) {
    let mut sql = String::from(" WHERE 1=1");
    let mut binds: Vec<String> = Vec::new();
    let mut push = |clause: &str, v: String| {
        binds.push(v);
        sql.push_str(&format!(" AND {clause} ${}", binds.len()));
    };
    if let Some(p) = project {
        push("project_id =", p.into());
    }
    if let Some(s) = &f.server {
        push("server =", s.clone());
    }
    if let Some(t) = &f.tool {
        push("tool =", t.clone());
    }
    if let Some(s) = f.since {
        push("ts >=", fmt_ts(s));
    }
    if let Some(u) = f.until {
        push("ts <", fmt_ts(u));
    }
    if listing {
        if let Some(s) = &f.status {
            push("status =", s.clone());
        }
        if let Some(t) = &f.trace_id {
            push("trace_id =", t.clone());
        }
    }
    (sql, binds)
}

pub(crate) async fn list(
    pool: &PgPool,
    project: Option<&str>,
    f: &ToolCallFilter,
    limit: usize,
) -> Result<ToolCallPage> {
    let limit = limit.clamp(1, MAX_TOOL_CALL_PAGE);
    let (mut sql, mut binds) = predicates(project, f, true);
    if let Some(cursor) = &f.cursor {
        let (ts, id) = decode_event_cursor(cursor)
            .ok_or_else(|| StoreError::Other(format!("invalid cursor {cursor:?}")))?;
        binds.push(ts);
        binds.push(id);
        let (a, b) = (binds.len() - 1, binds.len());
        sql.push_str(&format!(" AND (ts < ${a} OR (ts = ${a} AND id < ${b}))"));
    }
    let q = format!(
        "SELECT {COLS} FROM tool_calls{sql} ORDER BY ts DESC, id DESC LIMIT {}",
        limit + 1
    );
    let mut query = sqlx::query(&q);
    for b in binds {
        query = query.bind(b);
    }
    let rows = query.fetch_all(pool).await.map_err(pgerr)?;
    let mut calls = rows.iter().map(from_row).collect::<Result<Vec<_>>>()?;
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

pub(crate) async fn stats(
    pool: &PgPool,
    project: Option<&str>,
    f: &ToolCallFilter,
) -> Result<Vec<ToolCallStats>> {
    let (sql, binds) = predicates(project, f, false);
    let q = format!("SELECT server, tool, status, latency_ms, ts FROM tool_calls{sql}");
    let mut query = sqlx::query(&q);
    for b in binds {
        query = query.bind(b);
    }
    let rows = query.fetch_all(pool).await.map_err(pgerr)?;
    let mut samples: Vec<ToolCallSample> = Vec::with_capacity(rows.len());
    for r in &rows {
        let status: String = r.try_get(2).map_err(pgerr)?;
        let latency: Option<i64> = r.try_get(3).map_err(pgerr)?;
        let ts: String = r.try_get(4).map_err(pgerr)?;
        samples.push((
            r.try_get(0).map_err(pgerr)?,
            r.try_get(1).map_err(pgerr)?,
            parse_status(&status)?,
            latency.map(|v| v.max(0) as u64),
            parse_ts(&ts)?,
        ));
    }
    Ok(ToolCallStats::aggregate(samples))
}

pub(crate) async fn for_trace(
    pool: &PgPool,
    project: Option<&str>,
    trace_id: &str,
) -> Result<Vec<ToolCall>> {
    let rows = sqlx::query(&format!(
        "SELECT {COLS} FROM tool_calls WHERE trace_id = $1 \
           AND ($2::text IS NULL OR project_id = $2) ORDER BY ts ASC, id ASC"
    ))
    .bind(trace_id.to_string())
    .bind(project.map(str::to_string))
    .fetch_all(pool)
    .await
    .map_err(pgerr)?;
    rows.iter().map(from_row).collect()
}

fn parse_status(s: &str) -> Result<ToolCallStatus> {
    ToolCallStatus::parse(s).ok_or_else(|| StoreError::Other(format!("bad tool call status {s:?}")))
}

fn from_row(r: &PgRow) -> Result<ToolCall> {
    let text = |i: usize| r.try_get::<Option<String>, _>(i).map_err(pgerr);
    let parse_json = |s: Option<String>| -> Result<Option<serde_json::Value>> {
        Ok(match s {
            Some(s) => Some(serde_json::from_str(&s)?),
            None => None,
        })
    };
    let ts: String = r.try_get(5).map_err(pgerr)?;
    let received_at: String = r.try_get(6).map_err(pgerr)?;
    let status: String = r.try_get(13).map_err(pgerr)?;
    let metadata: String = r.try_get(19).map_err(pgerr)?;
    Ok(ToolCall {
        id: r.try_get(0).map_err(pgerr)?,
        project_id: r.try_get(1).map_err(pgerr)?,
        trace_id: text(2)?,
        span_id: text(3)?,
        parent_span_id: text(4)?,
        ts: parse_ts(&ts)?,
        received_at: parse_ts(&received_at)?,
        latency_ms: r
            .try_get::<Option<i64>, _>(7)
            .map_err(pgerr)?
            .map(|v| v.max(0) as u64),
        server: r.try_get(8).map_err(pgerr)?,
        tool: r.try_get(9).map_err(pgerr)?,
        mcp_method: text(10)?,
        protocol_version: text(11)?,
        transport: text(12)?,
        status: parse_status(&status)?,
        error_type: text(14)?,
        arguments: parse_json(text(15)?)?,
        result: parse_json(text(16)?)?,
        source: r.try_get(17).map_err(pgerr)?,
        api_key_id: text(18)?,
        metadata: serde_json::from_str(&metadata)?,
    })
}
