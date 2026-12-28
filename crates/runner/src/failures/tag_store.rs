//! Where finished tags go: the API, or a file of JSON lines that a later run continues.

use std::collections::HashSet;
use std::io::Write;

use anyhow::{bail, Context, Result};
use lighttrack_core::TraceAnnotation;
use serde_json::Value;

use super::source::listing;
use crate::cli::Cli;
use crate::http::post;

/// `(trace_id, evidence_digest)` of every trace a list has already tagged.
pub(super) type Seen = HashSet<(String, String)>;

const ANNOTATION_PAGE: usize = 1_000;

/// Every trace the API holds a tag for under the list `list`.
pub(super) fn already_stored(
    cli: &Cli,
    http: &reqwest::blocking::Client,
    project: &str,
    list: &str,
) -> Result<Seen> {
    let path =
        format!("/v1/trace-annotations?project={project}&taxonomy={list}&limit={ANNOTATION_PAGE}");
    let done: Vec<TraceAnnotation> = listing(cli, http, &path, "annotations")
        .context("reading the traces already tagged with this list")?;
    // The API ignores a parameter it does not know, so an unfiltered page looks like an answer. The
    // caller matches rows to traces by id and digest; what the query asked for is checked here.
    if let Some(x) = done
        .iter()
        .find(|t| t.taxonomy_id != list || t.project_id != project)
    {
        bail!(
            "asked for the tags of list {list} in '{project}' and got one of list {} in '{}': this \
             API does not filter as expected, so what is already tagged cannot be known",
            x.taxonomy_id,
            x.project_id
        );
    }
    Ok(done
        .into_iter()
        .map(|t| (t.trace_id, t.evidence_digest))
        .collect())
}

/// What an earlier run already wrote to `out` under this list. A half-written last line is a trace
/// not done yet.
pub(super) fn already_out(out: &str, taxonomy_id: &str) -> Result<Seen> {
    let text = match std::fs::read_to_string(out) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Seen::new()),
        Err(e) => return Err(e).with_context(|| format!("reading {out}")),
    };
    Ok(text
        .lines()
        .filter_map(|l| serde_json::from_str::<TraceAnnotation>(l).ok())
        .filter(|t| t.taxonomy_id == taxonomy_id)
        .map(|t| (t.trace_id, t.evidence_digest))
        .collect())
}

fn wire(rows: &[TraceAnnotation]) -> Result<Vec<Value>> {
    rows.iter()
        .map(|r| {
            let mut v = serde_json::to_value(r)?;
            if let Some(o) = v.as_object_mut() {
                o.remove("id");
            }
            Ok(v)
        })
        .collect()
}

pub(super) fn append(out: &str, rows: &[TraceAnnotation]) -> Result<()> {
    let mut text = String::new();
    if std::fs::read(out).is_ok_and(|b| b.last().is_some_and(|c| *c != b'\n')) {
        text.push('\n');
    }
    for v in wire(rows)? {
        text.push_str(&v.to_string());
        text.push('\n');
    }
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(out)
        .and_then(|mut f| f.write_all(text.as_bytes()))
        .with_context(|| format!("writing {out}"))
}

pub(super) fn send(
    cli: &Cli,
    http: &reqwest::blocking::Client,
    rows: &[TraceAnnotation],
) -> Result<()> {
    post(
        cli,
        http,
        "/v1/trace-annotations",
        &Value::Array(wire(rows)?),
    )
    .map(|_| ())
}
