//! `Surface::FailureModes`: which modes of one frozen taxonomy a trace shows (M34), and the rows
//! the summary counts.

use rusqlite::{params, params_from_iter, types::Value as Sql, Connection, Row};

use lighttrack_core::TraceAnnotation;

use super::trace_screens::newest_first;
use crate::codec::{fmt_ts, parse_ts};
use crate::{Result, TaggedTrace, TaggedTraces, TraceAnnotationFilter};

const COLS: &str = "id, project_id, trace_id, taxonomy_id, modes, none_fit, annotator, \
     evidence_digest, cost_usd, created_at";

/// All or none; the stored id survives a replacement.
pub(super) fn upsert(conn: &Connection, annotations: &[TraceAnnotation]) -> Result<Vec<String>> {
    let tx = conn.unchecked_transaction()?;
    let mut ids = Vec::with_capacity(annotations.len());
    {
        let mut stmt = tx.prepare(&format!(
            "INSERT INTO trace_annotations ({COLS}) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10) \
             ON CONFLICT (project_id, trace_id, taxonomy_id, evidence_digest) DO UPDATE SET \
             modes = excluded.modes, none_fit = excluded.none_fit, \
             annotator = excluded.annotator, cost_usd = excluded.cost_usd, \
             created_at = excluded.created_at RETURNING id"
        ))?;
        for a in annotations {
            ids.push(stmt.query_row(
                params![
                    a.id,
                    a.project_id,
                    a.trace_id,
                    a.taxonomy_id,
                    serde_json::to_string(&a.modes)?,
                    a.none_fit,
                    a.annotator,
                    a.evidence_digest,
                    a.cost_usd,
                    fmt_ts(a.created_at),
                ],
                |r| r.get(0),
            )?);
        }
    }
    tx.commit()?;
    Ok(ids)
}

pub(super) fn list(conn: &Connection, f: &TraceAnnotationFilter) -> Result<Vec<TraceAnnotation>> {
    let mut sql = format!("SELECT {COLS} FROM trace_annotations WHERE 1=1");
    let mut args: Vec<Sql> = Vec::new();
    let clauses = [
        ("project_id =", f.project.clone()),
        ("taxonomy_id =", f.taxonomy_id.clone()),
        ("trace_id =", f.trace_id.clone()),
        ("modes LIKE", f.mode_pattern()),
    ];
    for (clause, v) in clauses {
        if let Some(v) = v {
            args.push(v.into());
            sql.push_str(&format!(" AND {clause} ?{}", args.len()));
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

/// The newest annotation per trace: a trace re-read after it changed has one row per digest, and
/// counting both would make one failure two.
pub(super) fn tagged(conn: &Connection, project: &str, taxonomy: &str) -> Result<TaggedTraces> {
    let mut stmt = conn.prepare(
        "SELECT a.trace_id, a.modes, a.none_fit, \
           COALESCE((SELECT MIN(e.ts) FROM events e \
                     WHERE e.project_id = ?1 AND e.trace_id = a.trace_id), a.created_at), \
           EXISTS (SELECT 1 FROM trace_screens s WHERE s.project_id = ?1 \
                   AND s.trace_id = a.trace_id AND s.admitted_by = 'random') \
         FROM trace_annotations a \
         WHERE a.project_id = ?1 AND a.taxonomy_id = ?2 AND NOT EXISTS ( \
           SELECT 1 FROM trace_annotations b \
           WHERE b.project_id = ?1 AND b.taxonomy_id = ?2 AND b.trace_id = a.trace_id \
             AND (b.created_at > a.created_at OR (b.created_at = a.created_at AND b.id > a.id))) \
         ORDER BY a.trace_id",
    )?;
    let raws = stmt
        .query_map(params![project, taxonomy], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, bool>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, bool>(4)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let traces = raws
        .into_iter()
        .map(|(trace_id, modes, none_fit, seen_at, random)| {
            Ok(TaggedTrace {
                trace_id,
                modes: serde_json::from_str(&modes)?,
                none_fit,
                seen_at: parse_ts(&seen_at)?,
                random,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    let random_admitted: i64 = conn.query_row(
        "SELECT COUNT(DISTINCT trace_id) FROM trace_screens \
         WHERE project_id = ?1 AND admitted_by = 'random'",
        params![project],
        |r| r.get(0),
    )?;
    Ok(TaggedTraces {
        traces,
        random_admitted: random_admitted.max(0) as u64,
    })
}

struct Raw {
    head: (String, String, String, String),
    tags: (String, bool, String, String),
    tail: (Option<f64>, String),
}

fn map_raw(r: &Row) -> rusqlite::Result<Raw> {
    Ok(Raw {
        head: (r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?),
        tags: (r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?),
        tail: (r.get(8)?, r.get(9)?),
    })
}

fn from_raw(r: Raw) -> Result<TraceAnnotation> {
    Ok(TraceAnnotation {
        id: r.head.0,
        project_id: r.head.1,
        trace_id: r.head.2,
        taxonomy_id: r.head.3,
        modes: serde_json::from_str(&r.tags.0)?,
        none_fit: r.tags.1,
        annotator: r.tags.2,
        evidence_digest: r.tags.3,
        cost_usd: r.tail.0,
        created_at: parse_ts(&r.tail.1)?,
    })
}
