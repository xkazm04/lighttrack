//! `lt mcp calls` and `lt mcp report`: a connected MCP server's production tool calls.
//!
//! `report --benchmark <id>` joins each tool's production numbers with its latest tool-use eval:
//! the newest run of that benchmark, its per-case `tool` facts grouped by the first expected tool.
//! That is the "quality over time" screen: a tool can pass its eval and fail in production, or the
//! reverse, and the two numbers side by side say which.

use std::collections::BTreeMap;
use std::io::IsTerminal;

use anyhow::{bail, Context, Result};
use chrono::{Duration, SecondsFormat, Utc};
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
            (Utc::now() - Duration::seconds(s)).to_rfc3339_opts(SecondsFormat::Nanos, true)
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
    let joined = join(&stats, &runs);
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

/// Per tool: the latest eval run's pass rate (cases keyed by their first expected tool) beside the
/// production counts. A tool with only one side shows `null` for the other.
pub(crate) fn join(stats: &Value, runs: &Value) -> Value {
    let latest = runs.as_array().into_iter().flatten().max_by(|a, b| {
        let at = |r: &Value| r["created_at"].as_str().unwrap_or("").to_string();
        at(a).cmp(&at(b))
    });
    let mut eval: BTreeMap<String, (u64, u64)> = BTreeMap::new();
    for c in latest
        .and_then(|r| r["report"]["cases"].as_array())
        .into_iter()
        .flatten()
    {
        let Some(t) = c.get("tool") else { continue };
        let key = t["expected"][0].as_str().unwrap_or("(no call)").to_string();
        let e = eval.entry(key).or_default();
        e.0 += 1;
        e.1 += u64::from(c["pass"].as_bool().unwrap_or(false));
    }
    let mut rows: BTreeMap<String, Value> = BTreeMap::new();
    for s in stats.as_array().into_iter().flatten() {
        let tool = s["tool"].as_str().unwrap_or("?").to_string();
        rows.insert(
            tool.clone(),
            json!({ "tool": tool, "server": s["server"], "calls": s["calls"],
                    "error_rate": s["error_rate"], "p95_ms": s["p95_ms"],
                    "eval_cases": null, "eval_pass_rate": null }),
        );
    }
    for (tool, (n, pass)) in eval {
        let row = rows
            .entry(tool.clone())
            .or_insert_with(|| json!({ "tool": tool, "calls": 0, "error_rate": null }));
        row["eval_cases"] = json!(n);
        row["eval_pass_rate"] = json!(((pass as f64 / n as f64) * 1000.0).round() / 1000.0);
    }
    json!({
        "benchmark_run": latest.map(|r| r["id"].clone()),
        "tools": rows.into_values().collect::<Vec<_>>(),
    })
}

fn table(v: &Value) -> String {
    let mut out = vec![
        format!(
            "**Tools: production beside eval** (run {})",
            v["benchmark_run"].as_str().unwrap_or("none")
        ),
        String::new(),
        "| Tool | Calls | Error rate | p95 | Eval cases | Eval pass |".to_string(),
        "|---|---:|---:|---:|---:|---:|".to_string(),
    ];
    let opt = |x: &Value, f: &dyn Fn(f64) -> String| x.as_f64().map_or("—".to_string(), f);
    for r in v["tools"].as_array().into_iter().flatten() {
        out.push(format!(
            "| {} | {} | {} | {} | {} | {} |",
            r["tool"].as_str().unwrap_or("?"),
            r["calls"].as_u64().unwrap_or(0),
            opt(&r["error_rate"], &|x| format!("{:.1}%", x * 100.0)),
            opt(&r["p95_ms"], &|x| format!("{x} ms")),
            r["eval_cases"]
                .as_u64()
                .map_or("—".into(), |n| n.to_string()),
            opt(&r["eval_pass_rate"], &|x| format!("{:.1}%", x * 100.0)),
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
        let stats = json!([{ "server": "pets", "tool": "petstore_find_pets", "calls": 10,
                             "errors": 1, "error_rate": 0.1, "p95_ms": 40 }]);
        let runs = json!([
            { "id": "old", "created_at": "2026-12-01T00:00:00Z", "report": { "cases": [] } },
            { "id": "new", "created_at": "2026-12-14T00:00:00Z", "report": { "cases": [
                { "case": 1, "pass": true, "tool": { "expected": ["petstore_find_pets"] } },
                { "case": 2, "pass": false, "tool": { "expected": ["petstore_find_pets"] } },
                { "case": 3, "pass": true, "tool": { "expected": ["petstore_add_pet"] } },
            ] } },
        ]);
        let j = join(&stats, &runs);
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
        assert!(table(&j).contains("| petstore_find_pets | 10 | 10.0% | 40 ms | 2 | 50.0% |"));
    }
}
