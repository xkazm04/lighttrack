//! Failure modes (M34): the lists, one list in full, the per-mode counts and the tagged traces.
//!
//! A count here is never printed without the sentence saying what it is not. The reader is often a
//! model that will repeat the number, and "40 tagged" out of a pile picked for looking suspicious
//! turns into "40% of traffic" one step later.

use serde_json::Value;

use crate::md::{f, opt_f, opt_s, opt_u, s, short_ts, trunc, u, Align, Table};

/// Buckets shown per mode. The JSON has every one.
const RECENT_BUCKETS: usize = 3;

fn rows<'a>(v: &'a Value, key: &str) -> Option<&'a Vec<Value>> {
    v.get(key).and_then(Value::as_array)
}

/// `frozen 2026-12-01 10:00 by key-1`, or `draft`.
fn state(t: &Value) -> String {
    match opt_s(t, "frozen_at") {
        Some(at) => format!(
            "frozen {} by {}",
            short_ts(at),
            opt_s(t, "frozen_by").unwrap_or("?")
        ),
        None => s(t, "status").to_string(),
    }
}

/// How far reading had gone when the list was written, and whether it was still finding modes.
fn reading(t: &Value) -> String {
    let read = u(t, "traces_read");
    match opt_u(t, "last_new_mode_at") {
        Some(n) => format!("{read} read, last new mode at {n}"),
        None => format!("{read} read"),
    }
}

/// `{ "taxonomies": [...] }`.
pub(crate) fn taxonomies(v: &Value) -> Option<String> {
    let list = rows(v, "taxonomies")?;
    if list.is_empty() {
        return Some(
            "_No failure taxonomies: nothing has been counted, which is not the same as nothing \
             failing. Propose a list with `lt-runner failures propose`._"
                .to_string(),
        );
    }
    let mut t = Table::new(&[
        ("Name", Align::Left),
        ("Version", Align::Right),
        ("State", Align::Left),
        ("Modes", Align::Right),
        ("Traces", Align::Left),
        ("Proposed by", Align::Left),
        ("Id", Align::Left),
    ]);
    for r in list {
        t.row(vec![
            trunc(s(r, "name"), 28),
            u(r, "version").to_string(),
            state(r),
            rows(r, "modes").map_or(0, Vec::len).to_string(),
            reading(r),
            trunc(s(r, "proposed_by"), 28),
            s(r, "id").to_string(),
        ]);
    }
    let mut out = format!("**{} failure list(s)**\n\n{}", list.len(), t.render());
    if list.iter().all(|r| s(r, "status") == "draft") {
        out.push_str(
            "\n_Drafts only: traces are tagged under a frozen list. Read one with `lt failures \
             show <id>`, then `lt failures freeze <id>`._",
        );
    }
    Some(out)
}

/// One list with its definitions.
pub(crate) fn taxonomy(v: &Value) -> Option<String> {
    let modes = rows(v, "modes")?;
    let mut out = format!(
        "**{} v{}** ({})\n\n{} mode(s), proposed by {}, {}. Id `{}`.\n",
        s(v, "name"),
        u(v, "version"),
        state(v),
        modes.len(),
        s(v, "proposed_by"),
        reading(v),
        s(v, "id"),
    );
    for m in modes {
        out.push_str(&format!(
            "\n### {} (`{}`)\n\n{}\n",
            s(m, "title"),
            s(m, "key"),
            s(m, "definition")
        ));
        for e in strings(m, "exclusions") {
            out.push_str(&format!("- Not this: {e}\n"));
        }
        let examples = strings(m, "example_trace_ids");
        if !examples.is_empty() {
            out.push_str(&format!("- Examples: {}\n", ids(&examples)));
        }
    }
    if s(v, "status") == "draft" {
        out.push_str(&format!(
            "\n_A draft: nothing is counted under it. Freezing cannot be undone: `lt failures \
             freeze {}`._",
            s(v, "id")
        ));
    }
    Some(out)
}

/// The per-mode counts, or which of the three "nothing to count" states this is.
pub(crate) fn summary(v: &Value) -> Option<String> {
    let note = s(v, "note");
    match opt_s(v, "state")? {
        "no_taxonomy" => return Some(format!("**No failure taxonomy**\n\n{note}")),
        "draft_only" => return Some(format!("**Draft only**\n\n{note}")),
        _ => {}
    }
    let list = v.get("taxonomy")?;
    let modes = rows(v, "modes")?;
    let mut out = format!(
        "**{} v{}** ({})\n\n",
        s(list, "name"),
        u(list, "version"),
        state(list)
    );
    let tagged = u(v, "traces_tagged");
    if tagged == 0 {
        out.push_str(&format!("**Nothing tagged yet**\n\n{note}"));
        return Some(out);
    }
    out.push_str(&format!(
        "{tagged} trace(s) tagged: {} with no failure, {} failing in a way no mode names. {} were \
         picked at random.\n\n",
        u(v, "clean"),
        u(v, "none_fit"),
        u(v, "random_traces"),
    ));
    let recent = format!("Latest by {}", s(v, "bucket"));
    let mut t = Table::new(&[
        ("Mode", Align::Left),
        ("Tagged", Align::Right),
        ("Est. share", Align::Right),
        ("First seen", Align::Left),
        ("Last seen", Align::Left),
        (&recent, Align::Left),
        ("Examples", Align::Left),
    ]);
    for m in modes {
        let when = |k: &str| opt_s(m, k).map(short_ts).unwrap_or_default();
        t.row(vec![
            s(m, "key").to_string(),
            u(m, "tagged").to_string(),
            opt_f(m, "estimated_share").map(share).unwrap_or_default(),
            when("first_seen"),
            when("last_seen"),
            latest(m),
            ids(&strings(m, "example_trace_ids")),
        ]);
    }
    out.push_str(&t.render());
    out.push_str(&format!("\n{note}"));
    Some(out)
}

/// One decimal, unlike `md::pct`: a mode in 1 of 300 traces must not print as `0%`.
fn share(x: f64) -> String {
    format!("{:.1}%", x * 100.0)
}

/// The newest buckets, newest first: `2026-12-07: 2, 2026-11-30: 1`.
fn latest(m: &Value) -> String {
    rows(m, "buckets")
        .into_iter()
        .flatten()
        .rev()
        .take(RECENT_BUCKETS)
        .map(|b| format!("{}: {}", s(b, "start"), u(b, "count")))
        .collect::<Vec<_>>()
        .join(", ")
}

/// `{ "annotations": [...], "next_cursor"? }`.
pub(crate) fn annotations(v: &Value) -> Option<String> {
    let list = rows(v, "annotations")?;
    if list.is_empty() {
        return Some(
            "_No annotations match: no trace was tagged that way, which is not a finding that no \
             trace fails that way._"
                .to_string(),
        );
    }
    let mut t = Table::new(&[
        ("Trace", Align::Left),
        ("Modes", Align::Left),
        ("Annotator", Align::Left),
        ("Tagged", Align::Left),
    ]);
    for r in list {
        let hits: Vec<String> = rows(r, "modes")
            .into_iter()
            .flatten()
            .map(|h| format!("{} {:.2}", s(h, "key"), f(h, "score")))
            .collect();
        let none_fit = r.get("none_fit").and_then(Value::as_bool) == Some(true);
        let shown = match (hits.is_empty(), none_fit) {
            (true, true) => "(no mode fits)".to_string(),
            (true, false) => "(no failure)".to_string(),
            (false, true) => format!("{}, and one no mode names", hits.join(", ")),
            (false, false) => hits.join(", "),
        };
        t.row(vec![
            format!("`{}`", s(r, "trace_id")),
            shown,
            trunc(s(r, "annotator"), 28),
            short_ts(s(r, "created_at")),
        ]);
    }
    let mut out = format!(
        "**{} annotation(s)**\n\n{}\n_These traces were picked for reading, most because they \
         looked suspicious. Counting them does not give a rate._",
        list.len(),
        t.render()
    );
    if let Some(c) = opt_s(v, "next_cursor") {
        out.push_str(&format!("\n_More: cursor `{c}`._"));
    }
    Some(out)
}

fn strings<'a>(v: &'a Value, key: &str) -> Vec<&'a str> {
    rows(v, key)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect()
}

fn ids(list: &[&str]) -> String {
    list.iter()
        .map(|i| format!("`{i}`"))
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(test)]
#[path = "failure_modes_tests.rs"]
mod tests;
