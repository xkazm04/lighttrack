//! `get_benchmark_case_stats` (M32) — which cases still tell a benchmark's targets apart.
//!
//! Counts first, because the question is "how much of this suite still measures anything"; then
//! the cases that need a decision. Saturated cases with nothing against them are summarised as a
//! range list rather than a row each: forty identical rows would bury the four that matter.

use serde_json::Value;

use crate::md::{opt_s, s, u, Align, Table};

fn arr<'a>(v: &'a Value, key: &str) -> impl Iterator<Item = &'a Value> {
    v.get(key).and_then(Value::as_array).into_iter().flatten()
}

/// A case as a reader names it: its id when it has one, else `#<index>`.
fn case_name(c: &Value) -> String {
    match opt_s(c, "id") {
        Some(id) => format!("#{} `{id}`", u(c, "case")),
        None => format!("#{}", u(c, "case")),
    }
}

/// `passes/runs` per target, in the fold's target order.
fn cells(c: &Value) -> String {
    arr(c, "targets")
        .map(|t| format!("{} {}/{}", s(t, "target"), u(t, "passes"), u(t, "runs")))
        .collect::<Vec<_>>()
        .join(" · ")
}

fn flags(c: &Value) -> String {
    let mut out = Vec::new();
    if c.get("judge_check").and_then(Value::as_bool) == Some(true) {
        let by: Vec<&str> = arr(c, "judge_check_sources")
            .filter_map(Value::as_str)
            .collect();
        out.push(if by.is_empty() {
            "judge_check".to_string()
        } else {
            format!("judge_check ({})", by.join(", "))
        });
    }
    if c.get("unstable").and_then(Value::as_bool) == Some(true) {
        out.push("unstable".to_string());
    }
    let missing: Vec<&str> = arr(c, "unmeasured").filter_map(Value::as_str).collect();
    if !missing.is_empty() {
        out.push(format!("not measured: {}", missing.join(", ")));
    }
    out.join(" · ")
}

pub(crate) fn report(v: &Value) -> Option<String> {
    let bench = opt_s(v, "benchmark_id")?;
    let counts = v.get("counts")?;
    let n_runs = arr(v, "runs").count();
    let targets: Vec<&str> = arr(v, "targets").filter_map(Value::as_str).collect();
    let mut out = format!(
        "**case stats** · benchmark `{bench}` · {n_runs} run(s) over {} target(s) · labels: {}\n\n",
        targets.len(),
        s(v, "label_source"),
    );
    if n_runs == 0 {
        out.push_str("No comparable finished run to fold yet.\n");
    } else {
        out.push_str(&format!(
            "{} separating · {} hard · {} saturated",
            u(counts, "separating"),
            u(counts, "hard"),
            u(counts, "saturated"),
        ));
        if u(counts, "unclassified") > 0 {
            out.push_str(&format!(" · {} unclassified", u(counts, "unclassified")));
        }
        out.push_str(&format!(" · {} judge_check\n", u(counts, "judge_check")));
    }
    let excluded: Vec<String> = v
        .get("excluded")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .map(|(why, n)| format!("{why} {}", n.as_u64().unwrap_or(0)))
        .collect();
    if v.get("labels_truncated").and_then(Value::as_bool) == Some(true) {
        out.push_str(
            "Not every label was read: only the newest were checked, so a judge check may be missing.\n",
        );
    }
    if !excluded.is_empty() {
        out.push_str(&format!("Runs left out: {}\n", excluded.join(" · ")));
    }

    // Every case that is not a plain saturated one gets a row; those are the decisions.
    let plain = |c: &Value| opt_s(c, "class") == Some("saturated") && flags(c).is_empty();
    let mut t = Table::new(&[
        ("case", Align::Left),
        ("class", Align::Left),
        ("passes/runs", Align::Left),
        ("", Align::Left),
    ]);
    let mut rows = 0;
    for c in arr(v, "cases").filter(|c| !plain(c)) {
        rows += 1;
        t.row(vec![
            case_name(c),
            opt_s(c, "class").unwrap_or("unclassified").to_string(),
            cells(c),
            flags(c),
        ]);
    }
    if rows > 0 {
        out.push('\n');
        out.push_str(&t.render());
    }
    let retire: Vec<String> = arr(v, "cases")
        .filter(|c| plain(c))
        .map(case_name)
        .collect();
    if !retire.is_empty() {
        out.push_str(&format!(
            "\nSaturated with nothing against them ({}): {}\n",
            retire.len(),
            retire.join(", ")
        ));
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sample() -> Value {
        json!({
            "benchmark_id": "b1", "runs_requested": 5, "label_source": "any",
            "runs": [{ "id": "r1", "target": "a", "status": "passed" },
                     { "id": "r2", "target": "b", "status": "passed" }],
            "excluded": { "instrument_moved": 1 },
            "targets": ["a", "b"],
            "counts": { "separating": 1, "hard": 1, "saturated": 2, "unclassified": 0, "judge_check": 1 },
            "cases": [
                { "case": 1, "class": "saturated", "judge_check": false, "unstable": false,
                  "targets": [{ "target": "a", "runs": 1, "passes": 1 }, { "target": "b", "runs": 1, "passes": 1 }] },
                { "case": 2, "id": "issue-7", "class": "saturated", "judge_check": true,
                  "judge_check_sources": ["outcome:github-labels@v1"], "unstable": false,
                  "targets": [{ "target": "a", "runs": 1, "passes": 1 }, { "target": "b", "runs": 1, "passes": 1 }] },
                { "case": 3, "class": "hard", "judge_check": false, "unstable": false,
                  "targets": [{ "target": "a", "runs": 1, "passes": 0 }, { "target": "b", "runs": 1, "passes": 0 }] },
                { "case": 4, "class": "separating", "judge_check": false, "unstable": false,
                  "targets": [{ "target": "a", "runs": 1, "passes": 1 }, { "target": "b", "runs": 1, "passes": 0 }] },
            ]
        })
    }

    #[test]
    fn counts_lead_and_only_the_cases_needing_a_decision_get_a_row() {
        let md = report(&sample()).expect("rendered");
        for want in [
            "benchmark `b1` · 2 run(s) over 2 target(s) · labels: any",
            "1 separating · 1 hard · 2 saturated · 1 judge_check",
            "Runs left out: instrument_moved 1",
            "#2 `issue-7`",
            "judge_check (outcome:github-labels@v1)",
            "a 1/1 · b 0/1",
            "Saturated with nothing against them (1): #1",
        ] {
            assert!(md.contains(want), "missing `{want}` in:\n{md}");
        }
    }

    #[test]
    fn no_runs_is_said_rather_than_rendered_as_an_empty_suite() {
        let v = json!({
            "benchmark_id": "b1", "label_source": "any", "runs": [], "targets": [],
            "counts": { "separating": 0, "hard": 0, "saturated": 0, "unclassified": 0, "judge_check": 0 },
            "cases": []
        });
        let md = report(&v).expect("rendered");
        assert!(md.contains("No comparable finished run"), "{md}");
    }
}
