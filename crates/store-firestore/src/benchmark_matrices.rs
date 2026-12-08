//! `benchmark_matrices` collection: the stored cross-target verdict of a comparison. Append-only.
//!
//! Reads filter on `benchmark_id` alone and order client-side, so a fresh project needs no
//! hand-declared composite index (the same choice `contributions` makes); a benchmark's matrices
//! are one per comparison, so the page is small.

use serde_json::{json, Value};

use lighttrack_core::BenchmarkMatrix;
use lighttrack_store::Result;

use crate::codec::*;
use crate::rest::Rest;

const COLL: &str = "benchmark_matrices";
const MAX_LIST: usize = 200;

pub(crate) fn create(rest: &Rest, m: &BenchmarkMatrix) -> Result<()> {
    let mut f = Fields::new();
    f.insert("id".into(), json!(m.id));
    f.insert("benchmark_id".into(), json!(m.benchmark_id));
    f.insert("project_id".into(), json!(m.project_id));
    f.insert("status".into(), json!(m.status));
    f.insert("n_cases".into(), json!(m.n_cases as i64));
    f.insert("run_ids".into(), json!(serde_json::to_string(&m.run_ids)?));
    f.insert("summary".into(), json!(serde_json::to_string(&m.summary)?));
    f.insert("created_at".into(), json!(fmt_ts(m.created_at)));
    // `create_doc`, not `put_doc`: append-only, and a PATCH upsert would overwrite a stored verdict.
    rest.create_doc(COLL, &m.id, &f)
}

pub(crate) fn get(
    rest: &Rest,
    project: Option<&str>,
    benchmark_id: &str,
    matrix_id: Option<&str>,
) -> Result<Option<BenchmarkMatrix>> {
    if let Some(id) = matrix_id {
        let found = rest.get_doc(COLL, id)?.as_ref().map(from_doc).transpose()?;
        return Ok(found.filter(|m| m.benchmark_id == benchmark_id && in_scope(project, m)));
    }
    Ok(list(rest, project, benchmark_id, 1)?.into_iter().next())
}

pub(crate) fn list(
    rest: &Rest,
    project: Option<&str>,
    benchmark_id: &str,
    limit: usize,
) -> Result<Vec<BenchmarkMatrix>> {
    let filters: Vec<(&str, &str, Value)> = vec![("benchmark_id", "EQUAL", json!(benchmark_id))];
    let mut out: Vec<BenchmarkMatrix> = rest
        .query(COLL, &filters, None, None)?
        .iter()
        .map(from_doc)
        .collect::<Result<Vec<_>>>()?
        .into_iter()
        .filter(|m| in_scope(project, m))
        .collect();
    out.sort_by(|a, b| (b.created_at, &b.id).cmp(&(a.created_at, &a.id)));
    out.truncate(limit.clamp(1, MAX_LIST));
    Ok(out)
}

fn in_scope(project: Option<&str>, m: &BenchmarkMatrix) -> bool {
    project.is_none_or(|p| p == m.project_id)
}

fn from_doc(f: &Fields) -> Result<BenchmarkMatrix> {
    Ok(BenchmarkMatrix {
        id: freq(f, "id")?,
        benchmark_id: freq(f, "benchmark_id")?,
        project_id: freq(f, "project_id")?,
        status: freq(f, "status")?,
        n_cases: fi64(f, "n_cases").unwrap_or(0).max(0) as u32,
        run_ids: serde_json::from_str(&freq(f, "run_ids")?)?,
        summary: serde_json::from_str(&freq(f, "summary")?)?,
        created_at: parse_ts(&freq(f, "created_at")?)?,
    })
}
