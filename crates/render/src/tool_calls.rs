//! `list_tool_calls` (observed MCP tool calls) and `get_tool_call_stats` (per-tool health).

use serde_json::Value;

use crate::md::{commafy, opt_s, opt_u, pct, s, short_ts, status_glyph, trunc, u, Align, Table};

fn ms(v: Option<u64>) -> String {
    v.map_or_else(|| "—".to_string(), |m| format!("{m} ms"))
}

pub(crate) fn list(v: &Value) -> Option<String> {
    let rows = v.as_array()?;
    if rows.is_empty() {
        return Some("_No tool calls._".to_string());
    }
    let mut t = Table::new(&[
        ("When", Align::Left),
        ("Server", Align::Left),
        ("Tool", Align::Left),
        ("Status", Align::Left),
        ("Latency", Align::Right),
        ("Trace id", Align::Left),
    ]);
    for r in rows {
        let status = s(r, "status");
        let shown = match opt_s(r, "error_type") {
            Some(e) => format!("{} {status} ({e})", status_glyph(status)),
            None => format!("{} {status}", status_glyph(status)),
        };
        t.row(vec![
            short_ts(s(r, "ts")),
            trunc(s(r, "server"), 24),
            s(r, "tool").to_string(),
            shown,
            ms(opt_u(r, "latency_ms")),
            opt_s(r, "trace_id").unwrap_or("—").to_string(),
        ]);
    }
    Some(format!(
        "**{} tool call(s)** (newest first)\n\n{}",
        rows.len(),
        t.render()
    ))
}

pub(crate) fn stats(v: &Value) -> Option<String> {
    let rows = v.as_array()?;
    if rows.is_empty() {
        return Some("_No tool calls in this window._".to_string());
    }
    let mut t = Table::new(&[
        ("Server", Align::Left),
        ("Tool", Align::Left),
        ("Calls", Align::Right),
        ("Errors", Align::Right),
        ("Error rate", Align::Right),
        ("p50", Align::Right),
        ("p95", Align::Right),
        ("Last seen", Align::Left),
    ]);
    for r in rows {
        let errors = u(r, "errors");
        let rate = r.get("error_rate").and_then(Value::as_f64).unwrap_or(0.0);
        let rate_cell = if errors > 0 {
            format!("{} {}", status_glyph("error"), pct(rate))
        } else {
            pct(rate)
        };
        t.row(vec![
            trunc(s(r, "server"), 24),
            s(r, "tool").to_string(),
            commafy(u(r, "calls")),
            commafy(errors),
            rate_cell,
            ms(opt_u(r, "p50_ms")),
            ms(opt_u(r, "p95_ms")),
            short_ts(s(r, "last_seen")),
        ]);
    }
    Some(format!("**{} tool(s)**\n\n{}", rows.len(), t.render()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_failed_call_names_its_error_type() {
        let out = list(&json!([{
            "ts": "2026-12-14T10:00:00.000000000Z", "server": "petstore-mcp",
            "tool": "petstore_find_pets", "status": "error", "error_type": "_OTHER",
            "latency_ms": 12, "trace_id": "t1"
        }]))
        .unwrap();
        assert!(
            out.contains("petstore_find_pets") && out.contains("_OTHER"),
            "{out}"
        );
        assert!(out.contains("12 ms"));
        assert_eq!(list(&json!([])).unwrap(), "_No tool calls._");
    }

    #[test]
    fn stats_show_rate_and_percentiles() {
        let out = stats(&json!([{
            "server": "petstore-mcp", "tool": "petstore_find_pets", "calls": 3, "errors": 1,
            "error_rate": 0.3333, "p50_ms": 10, "p95_ms": 30,
            "last_seen": "2026-12-14T10:00:00.000000000Z"
        }]))
        .unwrap();
        assert!(out.contains("33.3%") || out.contains("33%"), "{out}");
        assert!(out.contains("30 ms"), "{out}");
    }
}
