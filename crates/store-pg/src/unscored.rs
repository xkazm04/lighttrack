//! The online scorer's work list as one anti-join - see `sqlite/unscored.rs` for why the trait
//! default (newest page, filter afterwards) is wrong, and for the semantics this matches: newest
//! first, `limit` counts *unscored* events, `metadata.prompt` narrows.

use sqlx::postgres::PgPool;

use lighttrack_core::LlmEvent;
use lighttrack_store::Result;

use crate::events::{from_row, COLS};
use crate::util::pgerr;

pub(crate) async fn list_unscored(
    pool: &PgPool,
    project: Option<&str>,
    prompt: Option<&str>,
    limit: usize,
) -> Result<Vec<LlmEvent>> {
    // The prompt predicate is only emitted when asked for: `::jsonb` raises on non-JSON text, and
    // SQL gives no short-circuit guarantee for `$2 IS NULL OR <cast>`.
    let prompt_cond = if prompt.is_some() {
        "AND (NULLIF(e.metadata,'')::jsonb)->>'prompt' = $2"
    } else {
        "AND $2::text IS NULL"
    };
    // Same for the project: `($1 IS NULL OR project_id = $1)` leaves a generic prepared plan free to
    // ignore idx_events_project_ts, and this is a newest-first scan of the largest table.
    let project_cond = if project.is_some() {
        "e.project_id = $1"
    } else {
        "$1::text IS NULL"
    };
    let rows = sqlx::query(&format!(
        "SELECT {COLS} FROM events e WHERE {project_cond} {prompt_cond}          AND NOT EXISTS (SELECT 1 FROM scores s WHERE s.event_id = e.id)          ORDER BY e.ts DESC, e.id DESC LIMIT $3"
    ))
    .bind(project.map(str::to_string))
    .bind(prompt.map(str::to_string))
    .bind(limit as i64)
    .fetch_all(pool)
    .await
    .map_err(pgerr)?;
    rows.iter().map(from_row).collect()
}
