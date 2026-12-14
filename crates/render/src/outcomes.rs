//! `list_outcomes` (M32) — the outcome ledger: what happened to an answer after it was served.
//!
//! The subject is printed in its wire form (`event:<id>`), so a row can be copied straight back
//! into `--subject`. The value is shown as compact JSON, truncated: it is a detail, and the row's
//! meaning is the signal.

use serde_json::Value;

use crate::md::{s, short_ts, trunc, Align, Table};

/// `{ "outcomes": [...], "next_cursor": … }`, or a bare array.
pub(crate) fn list(v: &Value) -> Option<String> {
    let rows = v
        .get("outcomes")
        .and_then(Value::as_array)
        .or_else(|| v.as_array())?;
    if rows.is_empty() {
        return Some("_No outcomes._".to_string());
    }
    let mut t = Table::new(&[
        ("Signal", Align::Left),
        ("Subject", Align::Left),
        ("Value", Align::Left),
        ("Actor", Align::Left),
        ("Source", Align::Left),
        ("Observed", Align::Left),
    ]);
    for r in rows {
        let value = match r.get("value") {
            None | Some(Value::Null) => String::new(),
            Some(Value::String(text)) => text.clone(),
            Some(other) => other.to_string(),
        };
        t.row(vec![
            trunc(s(r, "signal"), 24),
            trunc(s(r, "subject"), 34),
            trunc(&value, 30),
            trunc(s(r, "actor"), 18),
            trunc(s(r, "source"), 18),
            short_ts(s(r, "observed_at")),
        ]);
    }
    let mut out = format!("**{} outcome(s)**\n\n{}", rows.len(), t.render());
    if let Some(c) = v.get("next_cursor").and_then(Value::as_str) {
        out.push_str(&format!("\n_More: cursor `{c}`._"));
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_page_renders_its_rows_and_says_when_there_is_more() {
        let page = json!({
            "outcomes": [
                { "id": "o1", "subject": "event:e1", "signal": "labels_applied",
                  "value": ["bug", "p1"], "actor": "maintainer-7", "source": "connector:github",
                  "observed_at": "2026-12-01T10:00:00Z" },
                { "id": "o2", "subject": "trace:t1", "signal": "merged", "source": "sdk",
                  "observed_at": "2026-12-01T09:00:00Z" }
            ],
            "next_cursor": "abc"
        });
        let md = list(&page).expect("rendered");
        assert!(md.contains("**2 outcome(s)**"), "{md}");
        assert!(
            md.contains("labels_applied") && md.contains("event:e1"),
            "{md}"
        );
        assert!(md.contains(r#"["bug","p1"]"#), "{md}");
        assert!(md.contains("cursor `abc`"), "{md}");
    }

    #[test]
    fn an_empty_ledger_says_so_and_a_single_record_is_left_to_json() {
        assert_eq!(
            list(&json!({ "outcomes": [] })).as_deref(),
            Some("_No outcomes._")
        );
        assert!(list(&json!({ "id": "o1", "signal": "merged" })).is_none());
    }
}
