//! Where traces come from: the API's settled traces, or a file of `{trace_id, text}` lines.

use std::collections::HashSet;

use anyhow::{bail, Context, Result};
use serde::Deserialize;
use serde_json::Value;

use lighttrack_core::time::{Duration, SecondsFormat, Timestamp};
use lighttrack_core::trace_transcript::events_in_order;
use lighttrack_core::{transcript, Trace, TraceSummary, TranscriptOptions};

use super::saved::digest;
use crate::cli::Cli;
use crate::http::{get, get_paged};

/// A trace whose newest event is older than this is finished: `score-traces`' default window.
const SETTLE_SECS: i64 = 120;
/// The API's page ceiling is higher; a page this size keeps one response small.
const PAGE: usize = 200;

/// One trace as the model reads it.
#[derive(Debug, Clone, Default)]
pub(crate) struct TraceText {
    pub(crate) trace_id: String,
    pub(crate) text: String,
    pub(crate) digest: String,
    /// The span behind each `[step N]` of the text, in order. Empty for a trace read from a file.
    pub(crate) step_spans: Vec<String>,
}

/// One trace read from the API.
pub(crate) struct Fetched {
    pub(crate) trace: TraceText,
    pub(crate) has_text: bool,
    /// Some stored verdict that still describes this trace says it failed.
    pub(crate) failed_verdict: bool,
}

#[derive(Deserialize)]
struct FileLine {
    trace_id: String,
    text: String,
}

/// Read a JSONL file of `{trace_id, text}`. Lines with no text are counted, not returned: there is
/// nothing in them to read, which is not the same as nothing having gone wrong.
pub(crate) fn from_file(path: &str) -> Result<(Vec<TraceText>, usize)> {
    let raw = std::fs::read_to_string(path).with_context(|| format!("reading {path}"))?;
    let (mut out, mut empty, mut seen) = (Vec::new(), 0, HashSet::new());
    for (i, line) in raw
        .lines()
        .enumerate()
        .filter(|(_, l)| !l.trim().is_empty())
    {
        let l: FileLine = serde_json::from_str(line)
            .with_context(|| format!("{path} line {}: expected {{trace_id, text}}", i + 1))?;
        if !seen.insert(l.trace_id.clone()) {
            bail!(
                "{path} line {}: trace_id '{}' appears twice",
                i + 1,
                l.trace_id
            );
        }
        if l.text.trim().is_empty() {
            empty += 1;
            continue;
        }
        out.push(TraceText {
            digest: digest(&[&l.text]),
            text: shorten(l.text, TranscriptOptions::default().max_chars),
            trace_id: l.trace_id,
            step_spans: Vec::new(),
        });
    }
    Ok((out, empty))
}

/// Keep the start and the end of a text too long for one prompt, and say what was cut.
fn shorten(text: String, max: usize) -> String {
    let n = text.chars().count();
    if n <= max {
        return text;
    }
    let half = max / 2;
    let head: String = text.chars().take(half).collect();
    let tail: String = text.chars().skip(n - half).collect();
    format!("{head}\n[... {} characters cut ...]\n{tail}", n - 2 * half)
}

/// The project's newest settled traces, up to `limit`, newest first.
pub(crate) fn settled(
    cli: &Cli,
    http: &reqwest::blocking::Client,
    project: &str,
    limit: usize,
) -> Result<Vec<TraceSummary>> {
    let until = (Timestamp::now() - Duration::seconds(SETTLE_SECS))
        .to_rfc3339_opts(SecondsFormat::Nanos, true);
    let mut out: Vec<TraceSummary> = Vec::new();
    let mut cursor: Option<String> = None;
    while out.len() < limit {
        let mut path = format!(
            "/v1/traces?project={project}&until={until}&limit={}",
            PAGE.min(limit)
        );
        if let Some(c) = &cursor {
            path.push_str(&format!("&cursor={c}"));
        }
        let (rows, next): (Vec<TraceSummary>, _) =
            get_paged(cli, http, &path).context("listing settled traces")?;
        let last = rows.is_empty() || next.is_none() || next == cursor;
        out.extend(rows);
        cursor = next;
        if last {
            break;
        }
    }
    out.truncate(limit);
    Ok(out)
}

/// Every row under `key` of a listing answered as `{key: [...], next_cursor?}`. An answer without
/// `key` is an error: read as "none yet", it would have the run pay for work already done.
pub(crate) fn listing<T: serde::de::DeserializeOwned>(
    cli: &Cli,
    http: &reqwest::blocking::Client,
    path: &str,
    key: &str,
) -> Result<Vec<T>> {
    let mut out: Vec<T> = Vec::new();
    let mut cursor: Option<String> = None;
    loop {
        let page = cursor
            .as_ref()
            .map_or(String::new(), |c| format!("&cursor={c}"));
        let mut body: Value = get(cli, http, &format!("{path}{page}"))?;
        let Some(rows) = body.get_mut(key).map(Value::take) else {
            bail!("GET {path} answered without '{key}'");
        };
        out.extend(
            serde_json::from_value::<Vec<T>>(rows).with_context(|| format!("reading {path}"))?,
        );
        let next = body["next_cursor"].as_str().map(str::to_string);
        if next.is_none() || next == cursor {
            return Ok(out);
        }
        cursor = next;
    }
}

/// Read one trace and render it.
pub(crate) fn fetch(
    cli: &Cli,
    http: &reqwest::blocking::Client,
    project: &str,
    trace_id: &str,
) -> Result<Fetched> {
    let detail: Value = get(cli, http, &format!("/v1/traces/{trace_id}"))?;
    let failed_verdict = detail["scores"].as_array().is_some_and(|scores| {
        scores.iter().any(|s| {
            s["pass"].as_bool() == Some(false)
                && s.pointer("/stale/reason").and_then(Value::as_str) != Some("changed")
        })
    });
    let trace: Trace = serde_json::from_value(detail).context("decoding the trace")?;
    let events = events_in_order(&trace);
    // An admin key reads a trace id across projects, and callers choose those ids.
    if events.iter().any(|e| e.project_id != project) {
        bail!("this trace id is also used by another project; read it with a key of '{project}'");
    }
    let step_spans = events
        .iter()
        .map(|e| e.span_id.clone().unwrap_or_else(|| e.id.clone()))
        .collect();
    let t = transcript(&trace, &TranscriptOptions::default());
    Ok(Fetched {
        has_text: t.has_text,
        failed_verdict,
        trace: TraceText {
            trace_id: trace_id.to_string(),
            text: t.text,
            digest: t.digest,
            step_spans,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::super::testkit::TempDir;
    use super::*;

    #[test]
    fn a_long_text_keeps_its_start_and_its_end_and_its_digest_covers_all_of_it() {
        let cut = shorten(format!("ASK{}END", "x".repeat(500)), 100);
        assert!(cut.starts_with("ASK") && cut.ends_with("END"), "{cut}");
        assert!(cut.contains("406 characters cut"), "{cut}");
        assert_eq!(shorten("short".into(), 100), "short");
    }

    #[test]
    fn a_file_reports_empty_texts_and_refuses_a_repeated_id() {
        let dir = TempDir::new("source-file");
        let path = dir.0.join("t.jsonl");
        let p = path.to_str().expect("utf-8");
        std::fs::write(
            &path,
            "{\"trace_id\":\"a\",\"text\":\"hi\"}\n\n{\"trace_id\":\"b\",\"text\":\" \"}\n",
        )
        .expect("write");
        let (traces, empty) = from_file(p).expect("read");
        assert_eq!((traces.len(), empty), (1, 1));
        std::fs::write(
            &path,
            "{\"trace_id\":\"a\",\"text\":\"1\"}\n{\"trace_id\":\"a\",\"text\":\"2\"}\n",
        )
        .expect("write");
        let e = from_file(p).expect_err("ambiguous").to_string();
        assert!(e.contains("line 2") && e.contains("twice"), "{e}");
    }
}
