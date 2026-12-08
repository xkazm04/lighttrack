//! The online scorer's work list as one anti-join.
//!
//! The trait default reads the newest `limit` events and removes the scored ones afterwards, so when
//! the newest page is entirely scored it answers "nothing to do" while older unscored events exist -
//! and the scorer reads an empty list as done. Filtering in SQL makes `limit` mean "this many
//! *unscored* events".

use rusqlite::types::ToSql;
use rusqlite::Connection;

use lighttrack_core::LlmEvent;

use super::events::{from_raw, map_raw, COLS};
use crate::Result;

pub(super) fn list_unscored(
    conn: &Connection,
    project: Option<&str>,
    prompt: Option<&str>,
    limit: usize,
) -> Result<Vec<LlmEvent>> {
    let mut conds = vec!["NOT EXISTS (SELECT 1 FROM scores s WHERE s.event_id = events.id)"];
    let mut args: Vec<Box<dyn ToSql>> = Vec::new();
    if let Some(p) = project {
        conds.push("project_id = ?");
        args.push(Box::new(p.to_string()));
    }
    if let Some(t) = prompt {
        conds.push("json_extract(metadata, '$.prompt') = ?");
        args.push(Box::new(t.to_string()));
    }
    args.push(Box::new(limit as i64));
    let sql = format!(
        "SELECT {COLS} FROM events WHERE {} ORDER BY ts DESC, id DESC LIMIT ?",
        conds.join(" AND ")
    );
    let mut stmt = conn.prepare(&sql)?;
    let raws = stmt
        .query_map(rusqlite::params_from_iter(args.iter()), map_raw)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    raws.into_iter().map(from_raw).collect()
}
