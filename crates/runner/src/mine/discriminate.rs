//! Which cases still discriminate: read the benchmark's case statistics and sort every case into
//! "retire" or "keep against the judge".
//!
//! The statistics are the API's (`GET /v1/benchmarks/{id}/case-stats`): the runner asks rather
//! than refolding run scores itself, so the class a proposal acts on is the class `lt benchmarks
//! case-stats` shows.

use std::collections::BTreeMap;

use anyhow::Result;
use serde_json::Value;

use lighttrack_core::{BenchmarkCaseStats, CaseStat, Disposition};

use crate::cli::Cli;
use crate::http;

pub(crate) fn fetch(
    cli: &Cli,
    http: &reqwest::blocking::Client,
    benchmark: &str,
    runs: u32,
) -> Result<BenchmarkCaseStats> {
    http::get(
        cli,
        http,
        &format!("/v1/benchmarks/{benchmark}/case-stats?runs={runs}"),
    )
}

/// The benchmark's name: what the default proposal path is called after.
pub(crate) fn benchmark_name(
    cli: &Cli,
    http: &reqwest::blocking::Client,
    benchmark: &str,
) -> Result<String> {
    let b: Value = http::get(cli, http, &format!("/v1/benchmarks/{benchmark}"))?;
    Ok(b["name"].as_str().unwrap_or(benchmark).to_string())
}

/// The cases a proposal names, in case order. Everything else is kept without comment.
pub(crate) struct Sorted<'a> {
    pub(crate) retire: Vec<&'a CaseStat>,
    pub(crate) keep_judge_check: Vec<&'a CaseStat>,
}

pub(crate) fn sort(stats: &BenchmarkCaseStats) -> Sorted<'_> {
    let mut out = Sorted {
        retire: Vec::new(),
        keep_judge_check: Vec::new(),
    };
    for c in &stats.stats.cases {
        match c.disposition() {
            Disposition::Retire => out.retire.push(c),
            Disposition::KeepJudgeCheck => out.keep_judge_check.push(c),
            Disposition::Keep => {}
        }
    }
    out
}

/// ` (left out: 2 instrument_moved, 1 unfinished)`, or nothing.
pub(crate) fn excluded_note(excluded: &BTreeMap<String, u32>) -> String {
    if excluded.is_empty() {
        return String::new();
    }
    let parts: Vec<String> = excluded.iter().map(|(k, n)| format!("{n} {k}")).collect();
    format!(" (left out: {})", parts.join(", "))
}
