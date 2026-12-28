//! `Surface::FailureModes`: which modes of one frozen taxonomy a trace shows (M34), and the rows
//! the summary counts. The same statements as the SQLite backend, with `$n` binds.

use sqlx::postgres::{PgPool, PgRow};
use sqlx::Row;

use lighttrack_core::TraceAnnotation;
use lighttrack_store::{Result, TaggedTrace, TaggedTraces, TraceAnnotationFilter};

use crate::trace_screens::newest_first;
use crate::util::{fmt_ts, parse_ts, pgerr};

const COLS: &str = "id, project_id, trace_id, taxonomy_id, modes, none_fit, annotator, \
     evidence_digest, cost_usd, created_at";

/// All or none; the stored id survives a replacement.
pub(crate) async fn upsert(pool: &PgPool, annotations: &[TraceAnnotation]) -> Result<Vec<String>> {
    let sql = format!(
        "INSERT INTO trace_annotations ({COLS}) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10) \
         ON CONFLICT (project_id, trace_id, taxonomy_id, evidence_digest) DO UPDATE SET \
         modes = excluded.modes, none_fit = excluded.none_fit, \
         annotator = excluded.annotator, cost_usd = excluded.cost_usd, \
         created_at = excluded.created_at RETURNING id"
    );
    let mut tx = pool.begin().await.map_err(pgerr)?;
    let mut ids = Vec::with_capacity(annotations.len());
    for a in annotations {
        let id: String = sqlx::query_scalar(&sql)
            .bind(a.id.clone())
            .bind(a.project_id.clone())
            .bind(a.trace_id.clone())
            .bind(a.taxonomy_id.clone())
            .bind(serde_json::to_string(&a.modes)?)
            .bind(a.none_fit)
            .bind(a.annotator.clone())
            .bind(a.evidence_digest.clone())
            .bind(a.cost_usd)
            .bind(fmt_ts(a.created_at))
            .fetch_one(&mut *tx)
            .await
            .map_err(pgerr)?;
        ids.push(id);
    }
    tx.commit().await.map_err(pgerr)?;
    Ok(ids)
}

pub(crate) async fn list(pool: &PgPool, f: &TraceAnnotationFilter) -> Result<Vec<TraceAnnotation>> {
    let mut sql = format!("SELECT {COLS} FROM trace_annotations WHERE 1=1");
    let mut binds: Vec<String> = Vec::new();
    let clauses = [
        ("project_id =", f.project.clone()),
        ("taxonomy_id =", f.taxonomy_id.clone()),
        ("trace_id =", f.trace_id.clone()),
        ("modes LIKE", f.mode_pattern()),
    ];
    for (clause, v) in clauses {
        if let Some(v) = v {
            binds.push(v);
            sql.push_str(&format!(" AND {clause} ${}", binds.len()));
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

/// The newest annotation per trace: a trace re-read after it changed has one row per digest, and
/// counting both would make one failure two.
pub(crate) async fn tagged(pool: &PgPool, project: &str, taxonomy: &str) -> Result<TaggedTraces> {
    let rows = sqlx::query(
        "SELECT a.trace_id, a.modes, a.none_fit, \
           COALESCE((SELECT MIN(e.ts) FROM events e \
                     WHERE e.project_id = $1 AND e.trace_id = a.trace_id), a.created_at), \
           EXISTS (SELECT 1 FROM trace_screens s WHERE s.project_id = $1 \
                   AND s.trace_id = a.trace_id AND s.admitted_by = 'random') \
         FROM trace_annotations a \
         WHERE a.project_id = $1 AND a.taxonomy_id = $2 AND NOT EXISTS ( \
           SELECT 1 FROM trace_annotations b \
           WHERE b.project_id = $1 AND b.taxonomy_id = $2 AND b.trace_id = a.trace_id \
             AND (b.created_at > a.created_at OR (b.created_at = a.created_at AND b.id > a.id)))",
    )
    .bind(project.to_string())
    .bind(taxonomy.to_string())
    .fetch_all(pool)
    .await
    .map_err(pgerr)?;
    let traces = rows
        .iter()
        .map(|r| {
            let modes: String = r.try_get(1).map_err(pgerr)?;
            let seen_at: String = r.try_get(3).map_err(pgerr)?;
            Ok(TaggedTrace {
                trace_id: r.try_get(0).map_err(pgerr)?,
                modes: serde_json::from_str(&modes)?,
                none_fit: r.try_get(2).map_err(pgerr)?,
                seen_at: parse_ts(&seen_at)?,
                random: r.try_get(4).map_err(pgerr)?,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    let random_admitted: i64 = sqlx::query_scalar(
        "SELECT COUNT(DISTINCT trace_id) FROM trace_screens \
         WHERE project_id = $1 AND admitted_by = 'random'",
    )
    .bind(project.to_string())
    .fetch_one(pool)
    .await
    .map_err(pgerr)?;
    Ok(TaggedTraces {
        traces,
        random_admitted: random_admitted.max(0) as u64,
    })
}

fn from_row(r: &PgRow) -> Result<TraceAnnotation> {
    let text = |i: usize| -> Result<String> { r.try_get(i).map_err(pgerr) };
    Ok(TraceAnnotation {
        id: text(0)?,
        project_id: text(1)?,
        trace_id: text(2)?,
        taxonomy_id: text(3)?,
        modes: serde_json::from_str(&text(4)?)?,
        none_fit: r.try_get(5).map_err(pgerr)?,
        annotator: text(6)?,
        evidence_digest: text(7)?,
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
            (3, "taxonomy_id"),
            (4, "modes"),
            (5, "none_fit"),
            (8, "cost_usd"),
        ] {
            assert_eq!(names[i], want);
        }
    }
}
