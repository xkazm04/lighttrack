//! `get_outcome_coverage` and `list_outcome_policies` (M32) — the page `lt outcomes status` prints.
//!
//! One block, top to bottom the way the question is asked: which policy, how many answers have an
//! outcome, how many of those are decided, what was derived from them, whether the judge agrees —
//! and, last, how many labels a person typed. That last line is the point of the page: an
//! agreement measured with `0 labels entered by hand` cost nobody an afternoon of labelling.

use serde_json::Value;

use crate::md::{commafy, opt_f, opt_s, opt_u, s, short_ts, trunc, u, Align, Table};

fn n(v: &Value, key: &str) -> String {
    commafy(u(v, key))
}

pub(crate) fn coverage(v: &Value) -> Option<String> {
    let project = opt_s(v, "project_id")?;
    v.get("outcomes")?;
    let policy = v.get("policy").filter(|p| p.is_object());
    let mut out = match policy {
        Some(p) => format!(
            "**outcomes** · project `{project}` · policy `{}` v{}\n\n",
            s(p, "name"),
            u(p, "version")
        ),
        None => format!("**outcomes** · project `{project}` · no policy\n\n"),
    };
    let signals: Vec<String> = v
        .get("signals")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|g| match opt_s(g, "meaning") {
            Some(m) => format!("{} {} ({m})", s(g, "signal"), n(g, "count")),
            None => format!("{} {}", s(g, "signal"), n(g, "count")),
        })
        .collect();
    let mut t = Table::new(&[("", Align::Left), ("", Align::Right), ("", Align::Left)]);
    t.row(vec!["answers".into(), n(v, "answers"), String::new()]);
    t.row(vec![
        "outcomes arrived".into(),
        n(v, "outcomes"),
        signals.join(" · "),
    ]);
    if policy.is_some() {
        let mut waiting = format!(
            "pending {} · no signal {} · unusable {} · unresolved {}",
            n(v, "pending"),
            n(v, "no_signal"),
            n(v, "unusable"),
            n(v, "unresolved"),
        );
        if u(v, "ambiguous") > 0 {
            waiting.push_str(&format!(" · ambiguous {}", n(v, "ambiguous")));
        }
        t.row(vec!["settled".into(), n(v, "settled"), waiting]);
        if let Some(d) = v.get("derived") {
            let gap = u(v, "settled").saturating_sub(u(d, "labels"));
            let mut detail = format!("{} pass · {} fail", n(d, "pass"), n(d, "fail"));
            if gap > 0 {
                detail.push_str(&format!(
                    " · {} settled, not derived yet (`lt outcomes derive`)",
                    commafy(gap)
                ));
            }
            t.row(vec!["derived labels".into(), n(d, "labels"), detail]);
        }
    }
    out.push_str(&t.render());

    match policy {
        None => out.push_str(
            "\n_No outcome policy: the outcomes above are facts with no meaning yet. Write one \
             with `lt outcomes policy set`._\n",
        ),
        Some(_) => out.push_str(&agreement(v)),
    }
    let hand = u(v, "hand_labels");
    out.push_str(&format!(
        "\n{} label{} entered by hand\n",
        commafy(hand),
        if hand == 1 { "" } else { "s" }
    ));
    if v.get("truncated").and_then(Value::as_bool) == Some(true) {
        out.push_str(
            "\n_Truncated: the project holds more outcomes or labels than one read covers._\n",
        );
    }
    Some(out)
}

/// The judge's agreement with the derived labels, one line per judge and dimension, and the
/// outcome trust each one earns.
fn agreement(v: &Value) -> String {
    let rows: Vec<&Value> = v
        .get("agreement")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .collect();
    if rows.is_empty() {
        return "\njudge agreement: not measured. Run `lt judges calibrate --label-source \
                outcome:<policy>` once labels are derived.\n"
            .to_string();
    }
    let mut out = String::new();
    for a in rows {
        let on = match opt_s(a, "dimension") {
            Some(d) => format!(" on `{d}`"),
            None => String::new(),
        };
        let corrected = match (opt_u(a, "judge_passes_corrected"), opt_u(a, "corrected")) {
            (Some(k), Some(m)) => format!("; passes {k} of {m} corrected answers"),
            _ => String::new(),
        };
        out.push_str(&format!(
            "\njudge agreement: `{}`{on}: κ {:.3} over n={}{corrected}\n",
            s(a, "judge"),
            opt_f(a, "kappa").unwrap_or(0.0),
            u(a, "n"),
        ));
        // A reason is `code: sentence`; the code is the part that fits on a status line.
        let codes: Vec<&str> = a
            .get("reasons")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(|r| r.split(':').next().unwrap_or(r).trim())
            .collect();
        let why = if codes.is_empty() {
            String::new()
        } else {
            format!(" ({})", codes.join(", "))
        };
        out.push_str(&format!("outcome trust: **{}**{why}\n", s(a, "trust")));
    }
    if opt_s(v, "outcome_trust_mode") == Some("gate") {
        out.push_str("_Outcome trust may stand in for a missing human calibration on this server (`LIGHTTRACK_OUTCOME_TRUST=gate`)._\n");
    }
    out
}

/// `{ "policies": [...] }`: every version, newest first within a name.
pub(crate) fn policies(v: &Value) -> Option<String> {
    let rows = v.get("policies").and_then(Value::as_array)?;
    if rows.is_empty() {
        return Some("_No outcome policies._".to_string());
    }
    let mut t = Table::new(&[
        ("Policy", Align::Left),
        ("v", Align::Right),
        ("Signals", Align::Left),
        ("Settle", Align::Right),
        ("Dimension", Align::Left),
        ("Written", Align::Left),
    ]);
    for p in rows {
        let rule = p.get("rule")?;
        let signals: Vec<String> = rule
            .get("signals")
            .and_then(Value::as_object)
            .into_iter()
            .flatten()
            .map(|(k, m)| format!("{k}={}", m.as_str().unwrap_or("?")))
            .collect();
        t.row(vec![
            trunc(s(p, "name"), 28),
            u(p, "version").to_string(),
            trunc(&signals.join(", "), 60),
            format!("{}s", u(rule, "settle_secs")),
            trunc(s(rule, "dimension"), 24),
            short_ts(s(p, "created_at")),
        ]);
    }
    Some(format!(
        "**{} policy version(s)**\n\n{}",
        rows.len(),
        t.render()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn lab() -> Value {
        json!({
            "project_id": "triage", "policies": ["github-labels"],
            "policy": { "name": "github-labels", "version": 1, "rule": {} },
            "answers": 144, "outcomes": 144,
            "signals": [{ "signal": "labels_applied", "count": 144, "meaning": "reference" }],
            "settled": 144, "pending": 0, "no_signal": 0, "unusable": 0, "unresolved": 0,
            "ambiguous": 0,
            "derived": { "labeler": "outcome:github-labels@v1", "labels": 144, "pass": 100, "fail": 44 },
            "agreement": [{ "judge": "anthropic/claude-fable-5-2", "dimension": "triage_correct",
                            "kappa": 0.5719, "n": 144, "judge_passes_corrected": 21,
                            "corrected": 44, "trust": "untrusted",
                            "reasons": ["kappa_below_bar: kappa 0.572 is below the bar 0.600"] }],
            "hand_labels": 0, "outcome_trust_mode": "report", "truncated": false
        })
    }

    #[test]
    fn the_status_block_reads_top_to_bottom_and_ends_on_the_hand_label_count() {
        let md = coverage(&lab()).expect("rendered");
        for want in [
            "project `triage` · policy `github-labels` v1",
            "labels_applied 144 (reference)",
            "100 pass · 44 fail",
            "κ 0.572 over n=144; passes 21 of 44 corrected answers",
            "outcome trust: **untrusted** (kappa_below_bar)",
            "0 labels entered by hand",
        ] {
            assert!(md.contains(want), "missing `{want}` in:\n{md}");
        }
        assert!(!md.contains("not derived yet"), "{md}");
    }

    #[test]
    fn a_project_with_no_policy_or_no_derive_says_what_to_do_next() {
        let mut v = lab();
        v["derived"] = json!({ "labels": 100, "pass": 60, "fail": 40 });
        v["agreement"] = json!([]);
        v["hand_labels"] = json!(1);
        let md = coverage(&v).expect("rendered");
        assert!(md.contains("44 settled, not derived yet"), "{md}");
        assert!(md.contains("judge agreement: not measured"), "{md}");
        assert!(md.contains("1 label entered by hand"), "{md}");

        let bare = json!({ "project_id": "p", "policy": null, "answers": 3, "outcomes": 2,
                           "signals": [{ "signal": "merged", "count": 2, "meaning": null }],
                           "hand_labels": 0 });
        let md = coverage(&bare).expect("rendered");
        assert!(md.contains("no policy") && md.contains("merged 2"), "{md}");
        assert!(md.contains("lt outcomes policy set"), "{md}");
        assert!(
            coverage(&json!({ "outcomes": [] })).is_none(),
            "the ledger page is not this page"
        );
    }

    #[test]
    fn policies_list_one_row_per_version() {
        let v = json!({ "policies": [
            { "name": "github-labels", "version": 2, "created_at": "2026-12-14T10:00:00Z",
              "rule": { "signals": { "labels_applied": "reference", "reverted": "fail" },
                        "settle_secs": 3600, "dimension": "triage_correct" } },
            { "name": "github-labels", "version": 1, "created_at": "2026-12-01T10:00:00Z",
              "rule": { "signals": { "labels_applied": "reference" }, "settle_secs": 0 } }
        ]});
        let md = policies(&v).expect("rendered");
        assert!(md.contains("**2 policy version(s)**"), "{md}");
        assert!(
            md.contains("labels_applied=reference, reverted=fail"),
            "{md}"
        );
        assert!(
            md.contains("3600s") && md.contains("triage_correct"),
            "{md}"
        );
        assert_eq!(
            policies(&json!({ "policies": [] })).as_deref(),
            Some("_No outcome policies._")
        );
    }
}
