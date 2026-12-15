//! `lt mcp calls` and `lt mcp report`: a connected MCP server's production tool calls.
//!
//! `report --benchmark <id>` joins each tool's production numbers with its latest tool-use eval:
//! the newest run of that benchmark, its per-case `tool` facts grouped by the first expected tool.
//! That is the "quality over time" screen: a tool can pass its eval and fail in production, or the
//! reverse, and the two numbers side by side say which.

use std::io::IsTerminal;

use anyhow::{bail, Context, Result};
use lighttrack_core::time::{Duration, SecondsFormat, Timestamp};
use lighttrack_core::{latest_tool_run, tool_report, BenchmarkRun, ToolCallStats};
use reqwest::Method;
use serde_json::{json, Value};

use crate::cli::Cli;
use crate::http::{call, client, url};

pub(crate) struct CallsArgs<'a> {
    pub(crate) project: Option<&'a str>,
    pub(crate) server: Option<&'a str>,
    pub(crate) tool: Option<&'a str>,
    pub(crate) status: Option<&'a str>,
    pub(crate) since: Option<&'a str>,
    pub(crate) limit: usize,
    pub(crate) cursor: Option<&'a str>,
}

/// `1h`, `30m`, `7d`, `45s` → an RFC3339 instant that long ago; anything else passes through (the
/// API answers a malformed timestamp with a 400 that names it).
pub(crate) fn since_arg(raw: &str) -> String {
    let raw = raw.trim();
    let (num, unit) = raw.split_at(raw.len().saturating_sub(1));
    let secs = match (num.parse::<i64>(), unit) {
        (Ok(n), "s") => Some(n),
        (Ok(n), "m") => Some(n * 60),
        (Ok(n), "h") => Some(n * 3600),
        (Ok(n), "d") => Some(n * 86_400),
        _ => None,
    };
    match secs {
        Some(s) if s >= 0 => {
            (Timestamp::now() - Duration::seconds(s)).to_rfc3339_opts(SecondsFormat::Nanos, true)
        }
        _ => raw.to_string(),
    }
}

/// Append `&k=v` for each present value, percent-encoding the few characters a query cannot carry.
fn push(path: &mut String, pairs: &[(&str, Option<String>)]) {
    for (k, v) in pairs {
        if let Some(v) = v.as_deref().filter(|v| !v.is_empty()) {
            let enc: String = v
                .chars()
                .map(|c| match c {
                    '+' => "%2B".to_string(),
                    '&' => "%26".to_string(),
                    '#' => "%23".to_string(),
                    ' ' => "%20".to_string(),
                    c => c.to_string(),
                })
                .collect();
            path.push_str(&format!("&{k}={enc}"));
        }
    }
}

pub(crate) fn calls_path(a: &CallsArgs) -> String {
    let mut p = format!("/v1/tool-calls?limit={}", a.limit);
    push(
        &mut p,
        &[
            ("project", a.project.map(str::to_string)),
            ("server", a.server.map(str::to_string)),
            ("tool", a.tool.map(str::to_string)),
            ("status", a.status.map(str::to_string)),
            ("since", a.since.map(since_arg)),
            ("cursor", a.cursor.map(str::to_string)),
        ],
    );
    p
}

pub(crate) fn stats_path(
    project: Option<&str>,
    server: Option<&str>,
    since: Option<&str>,
) -> String {
    let mut p = "/v1/tool-calls/stats?".to_string();
    push(
        &mut p,
        &[
            ("project", project.map(str::to_string)),
            ("server", server.map(str::to_string)),
            ("since", since.map(since_arg)),
        ],
    );
    p.replacen("?&", "?", 1).trim_end_matches('?').to_string()
}

pub(crate) fn calls(cli: &Cli, a: &CallsArgs) -> Result<()> {
    call(cli, Method::GET, &calls_path(a), None, "list_tool_calls")
}

pub(crate) fn report(
    cli: &Cli,
    project: Option<&str>,
    server: Option<&str>,
    since: Option<&str>,
    benchmark: Option<&str>,
) -> Result<()> {
    let path = stats_path(project, server, since);
    let Some(bench) = benchmark else {
        return call(cli, Method::GET, &path, None, "get_tool_call_stats");
    };
    let stats = get(cli, &path)?;
    let runs = get(cli, &format!("/v1/benchmarks/{bench}/runs"))?;
    let joined = join(&stats, &runs)?;
    if cli.json || !std::io::stdout().is_terminal() {
        println!("{}", serde_json::to_string_pretty(&joined)?);
    } else {
        println!("{}", table(&joined));
    }
    Ok(())
}

fn get(cli: &Cli, path: &str) -> Result<Value> {
    let mut req = client().get(url(&cli.base, path));
    if let Some(k) = &cli.key {
        req = req.bearer_auth(k);
    }
    let resp = req.send().with_context(|| format!("GET {path}"))?;
    let status = resp.status();
    let text = resp.text()?;
    if !status.is_success() {
        bail!("GET {path}: HTTP {}: {text}", status.as_u16());
    }
    serde_json::from_str(&text).with_context(|| format!("GET {path}: not JSON"))
}

/// Per tool: the latest tool-use run's pass rate beside the production counts (D67's join, shared
/// with the viewer's `/ui/tools`). A tool with only one side shows `null` for the other.
pub(crate) fn join(stats: &Value, runs: &Value) -> Result<Value> {
    let stats: Vec<ToolCallStats> =
        serde_json::from_value(stats.clone()).context("tool-call stats: unexpected shape")?;
    let runs: Vec<BenchmarkRun> =
        serde_json::from_value(runs.clone()).context("benchmark runs: unexpected shape")?;
    let report = tool_report(&stats, latest_tool_run(&runs));
    let rate = |x: f64| (x * 1000.0).round() / 1000.0;
    let tools: Vec<Value> = report
        .rows
        .iter()
        .map(|r| {
            let p = r.production.as_ref();
            json!({
                "tool": r.tool,
                "server": p.map(|p| &p.server),
                "calls": p.map_or(0, |p| p.calls),
                "error_rate": p.map(|p| p.error_rate),
                "p95_ms": p.and_then(|p| p.p95_ms),
                "eval_cases": r.eval.as_ref().map(|e| e.cases),
                "eval_pass_rate": r.eval.as_ref().map(|e| rate(e.pass_rate)),
                "reading": r.reading().label(),
            })
        })
        .collect();
    Ok(json!({ "benchmark_run": report.benchmark_run, "tools": tools }))
}

fn table(v: &Value) -> String {
    let mut out = vec![
        format!(
            "**Tools: production beside eval** (run {})",
            v["benchmark_run"].as_str().unwrap_or("none")
        ),
        String::new(),
        "| Tool | Calls | Error rate | p95 | Eval cases | Eval pass | Reading |".to_string(),
        "|---|---:|---:|---:|---:|---:|---|".to_string(),
    ];
    let opt = |x: &Value, f: &dyn Fn(f64) -> String| x.as_f64().map_or("—".to_string(), f);
    for r in v["tools"].as_array().into_iter().flatten() {
        out.push(format!(
            "| {} | {} | {} | {} | {} | {} | {} |",
            r["tool"].as_str().unwrap_or("?"),
            r["calls"].as_u64().unwrap_or(0),
            opt(&r["error_rate"], &|x| format!("{:.1}%", x * 100.0)),
            opt(&r["p95_ms"], &|x| format!("{x} ms")),
            r["eval_cases"]
                .as_u64()
                .map_or("—".into(), |n| n.to_string()),
            opt(&r["eval_pass_rate"], &|x| format!("{:.1}%", x * 100.0)),
            r["reading"].as_str().unwrap_or(""),
        ));
    }
    out.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_since_becomes_a_timestamp_and_absolute_passes_through() {
        let t = since_arg("1h");
        assert!(t.ends_with('Z') && t.len() == 30, "{t}");
        assert_eq!(since_arg("2026-12-14T00:00:00Z"), "2026-12-14T00:00:00Z");
        assert_eq!(stats_path(None, None, None), "/v1/tool-calls/stats");
        let p = stats_path(Some("p1"), Some("pets"), Some("2026-12-14T00:00:00+01:00"));
        assert_eq!(
            p,
            "/v1/tool-calls/stats?project=p1&server=pets&since=2026-12-14T00:00:00%2B01:00"
        );
    }

    #[test]
    fn report_joins_production_and_the_latest_eval_run() {
        // The API's own shapes: `GET /v1/tool-calls/stats` rows and `GET /v1/benchmarks/{id}/runs`,
        // which lists runs newest first.
        let stats = json!([{ "server": "pets", "tool": "petstore_find_pets", "calls": 10,
                             "errors": 1, "error_rate": 0.1, "p95_ms": 40,
                             "last_seen": "2026-12-14T00:00:00Z" }]);
        let runs = json!([
            { "id": "new", "benchmark_id": "b", "started_at": "2026-12-14T00:00:00Z",
              "report": { "cases": [
                { "case": 1, "pass": true, "tool": { "expected": ["petstore_find_pets"] } },
                { "case": 2, "pass": false, "tool": { "expected": ["petstore_find_pets"] } },
                { "case": 3, "pass": true, "tool": { "expected": ["petstore_add_pet"] } },
            ] } },
            { "id": "old", "benchmark_id": "b", "started_at": "2026-12-01T00:00:00Z",
              "report": { "cases": [] } },
        ]);
        let j = join(&stats, &runs).unwrap();
        assert_eq!(j["benchmark_run"], "new");
        let tools = j["tools"].as_array().unwrap();
        let find = tools
            .iter()
            .find(|t| t["tool"] == "petstore_find_pets")
            .unwrap();
        assert_eq!(
            (find["calls"].as_u64(), find["eval_pass_rate"].as_f64()),
            (Some(10), Some(0.5))
        );
        let add = tools
            .iter()
            .find(|t| t["tool"] == "petstore_add_pet")
            .unwrap();
        assert_eq!(
            (add["calls"].as_u64(), add["eval_cases"].as_u64()),
            (Some(0), Some(1))
        );
        assert!(table(&j)
            .contains("| petstore_find_pets | 10 | 10.0% | 40 ms | 2 | 50.0% | fails both |"));
        assert_eq!(add["reading"], "not called in production");
    }
}
