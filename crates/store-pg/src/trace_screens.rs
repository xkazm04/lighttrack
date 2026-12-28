//! `Surface::FailureModes`: one screener's look at one trace (M34). The same statements as the
//! SQLite backend, with `$n` binds.

use sqlx::postgres::{PgPool, PgRow};
use sqlx::Row;

use lighttrack_core::TraceScreen;
use lighttrack_store::codec::decode_event_cursor;
use lighttrack_store::{Result, TraceScreenFilter};

use crate::util::{fmt_ts, parse_enum, parse_ts, pgerr};

const COLS: &str = "id, project_id, trace_id, screener, suspicion, signals, evidence_digest, \
     admitted_by, cost_usd, created_at";

/// All or none. The stored id survives a replacement.
pub(crate) async fn upsert(pool: &PgPool, screens: &[TraceScreen]) -> Result<Vec<String>> {
    let sql = format!(
        "INSERT INTO trace_screens ({COLS}) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10) \
         ON CONFLICT (project_id, trace_id, screener, evidence_digest) DO UPDATE SET \
         suspicion = excluded.suspicion, signals = excluded.signals, \
         admitted_by = excluded.admitted_by, cost_usd = excluded.cost_usd, \
         created_at = excluded.created_at RETURNING id"
    );
    let mut tx = pool.begin().await.map_err(pgerr)?;
    let mut ids = Vec::with_capacity(screens.len());
    for s in screens {
        let id: String = sqlx::query_scalar(&sql)
            .bind(s.id.clone())
            .bind(s.project_id.clone())
            .bind(s.trace_id.clone())
            .bind(s.screener.clone())
            .bind(s.suspicion)
            .bind(serde_json::to_string(&s.signals)?)
            .bind(s.evidence_digest.clone())
            .bind(s.admitted_by.map(|a| a.as_str()))
            .bind(s.cost_usd)
            .bind(fmt_ts(s.created_at))
            .fetch_one(&mut *tx)
            .await
            .map_err(pgerr)?;
        ids.push(id);
    }
    tx.commit().await.map_err(pgerr)?;
    Ok(ids)
}

pub(crate) async fn list(pool: &PgPool, f: &TraceScreenFilter) -> Result<Vec<TraceScreen>> {
    let mut sql = format!("SELECT {COLS} FROM trace_screens WHERE 1=1");
    let mut binds: Vec<String> = Vec::new();
    let equals = [
        ("project_id", f.project.clone()),
        ("trace_id", f.trace_id.clone()),
        ("screener", f.screener.clone()),
        ("admitted_by", f.admitted_by.map(|a| a.as_str().to_string())),
    ];
    for (col, v) in equals {
        if let Some(v) = v {
            binds.push(v);
            sql.push_str(&format!(" AND {col} = ${}", binds.len()));
        }
    }
    newest_first(
        &mut sql,
        &mut binds,
        f.cursor.as_deref(),
        f.effective_limit(),
    );
    let mut q = sqlx::query(&sql);
    for b in binds {
        q = q.bind(b);
    }
    let rows = q.fetch_all(pool).await.map_err(pgerr)?;
    rows.iter().map(from_row).collect()
}

/// The keyset clause, order and page bound the two M34 listings share, over `(created_at, id)`.
pub(crate) fn newest_first(
    sql: &mut String,
    binds: &mut Vec<String>,
    cursor: Option<&str>,
    limit: usize,
) {
    if let Some((ts, id)) = cursor.and_then(decode_event_cursor) {
        binds.push(ts);
        let t = binds.len();
        binds.push(id);
        sql.push_str(&format!(
            " AND (created_at < ${t} OR (created_at = ${t} AND id < ${}))",
            t + 1
        ));
    }
    sql.push_str(&format!(" ORDER BY created_at DESC, id DESC LIMIT {limit}"));
}

fn from_row(r: &PgRow) -> Result<TraceScreen> {
    let text = |i: usize| -> Result<String> { r.try_get(i).map_err(pgerr) };
    Ok(TraceScreen {
        id: text(0)?,
        project_id: text(1)?,
        trace_id: text(2)?,
        screener: text(3)?,
        suspicion: r.try_get(4).map_err(pgerr)?,
        signals: serde_json::from_str(&text(5)?)?,
        evidence_digest: text(6)?,
        admitted_by: r
            .try_get::<Option<String>, _>(7)
            .map_err(pgerr)?
            .as_deref()
            .map(|s| parse_enum("trace_screens.admitted_by", s))
            .transpose()?,
        cost_usd: r.try_get(8).map_err(pgerr)?,
        created_at: parse_ts(&text(9)?)?,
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
        assert_eq!(names.len(), 10);
        for (i, want) in [
            (4, "suspicion"),
            (5, "signals"),
            (7, "admitted_by"),
            (8, "cost_usd"),
        ] {
            assert_eq!(names[i], want);
        }
    }
}
