//! `list_labels`, `list_calibrations` and `get_judge_trust` (M11) — the human verdict ledger and
//! whether the judge may be believed.
//!
//! The trust view leads with the verdict word and then the numbers behind it, because "untrusted"
//! on its own is not actionable: κ, the bar it missed, and the `n` it rests on are what tell an
//! operator whether to recalibrate or to change judges. `unknown` is rendered as its own line
//! rather than as a dash — it is a distinct answer, not a missing one.

use serde_json::Value;

use crate::md::{opt_b, opt_f, opt_s, opt_u, pass_glyph, s, short_ts, trunc, Align, Table};

/// `{ "labels": [...], "next_cursor": … }`, or a bare array.
pub(crate) fn list(v: &Value) -> Option<String> {
    let rows = v
        .get("labels")
        .and_then(Value::as_array)
        .or_else(|| v.as_array())?;
    if rows.is_empty() {
        return Some("_No labels._".to_string());
    }
    let mut t = Table::new(&[
        ("", Align::Left),
        ("Value", Align::Right),
        ("Subject", Align::Left),
        ("Labeler", Align::Left),
        ("Rubric", Align::Left),
        ("When", Align::Left),
        ("Note", Align::Left),
    ]);
    for r in rows {
        let subject = r.get("subject").map(subject_str).unwrap_or_default();
        t.row(vec![
            pass_glyph(opt_b(r, "pass")).to_string(),
            format!("{:.2}", opt_f(r, "value").unwrap_or(0.0)),
            trunc(&subject, 30),
            trunc(s(r, "labeler"), 22),
            trunc(s(r, "rubric_id"), 12),
            short_ts(s(r, "created_at")),
            trunc(s(r, "note"), 34),
        ]);
    }
    let mut out = format!("**{} label(s)**\n\n{}", rows.len(), t.render());
    if let Some(c) = v.get("next_cursor").and_then(Value::as_str) {
        out.push_str(&format!("\n_More: cursor `{c}`._"));
    }
    Some(out)
}

/// `{"type":"event","id":"…"}` → `event:…`, the same form the API's `subject=` filter accepts, so a
/// row can be copied straight back into a query.
fn subject_str(v: &Value) -> String {
    match (
        v.get("type").and_then(Value::as_str),
        v.get("id").and_then(Value::as_str),
    ) {
        (Some(k), Some(id)) => format!("{k}:{id}"),
        _ => String::new(),
    }
}

/// `{ "calibrations": [...] }`, or a bare array.
pub(crate) fn calibrations(v: &Value) -> Option<String> {
    let rows = v
        .get("calibrations")
        .and_then(Value::as_array)
        .or_else(|| v.as_array())?;
    if rows.is_empty() {
        return Some(
            "_No calibrations — every judge here is `unknown`, not untrusted._".to_string(),
        );
    }
    // M32: a "Labels" column only when some row was measured against outcome-derived labels, so
    // a ledger of human-sourced calibrations prints exactly what it always did.
    let sourced = rows.iter().any(|r| opt_s(r, "label_source").is_some());
    let mut cols = vec![
        ("", Align::Left),
        ("κ", Align::Right),
        ("bar", Align::Right),
        ("n", Align::Right),
        ("MAE", Align::Right),
        ("Judge", Align::Left),
        ("Rubric", Align::Left),
        ("When", Align::Left),
    ];
    if sourced {
        cols.push(("Labels", Align::Left));
    }
    let mut t = Table::new(&cols);
    for r in rows {
        let mut cells = vec![
            pass_glyph(opt_b(r, "trusted")).to_string(),
            format!("{:.3}", opt_f(r, "kappa").unwrap_or(0.0)),
            format!("{:.2}", opt_f(r, "kappa_bar").unwrap_or(0.0)),
            opt_u(r, "n").unwrap_or(0).to_string(),
            format!("{:.3}", opt_f(r, "mae").unwrap_or(0.0)),
            trunc(s(r, "judge"), 28),
            trunc(s(r, "rubric_id"), 14),
            short_ts(s(r, "created_at")),
        ];
        if sourced {
            cells.push(trunc(opt_s(r, "label_source").unwrap_or("human"), 32));
        }
        t.row(cells);
    }
    Some(format!(
        "**{} calibration(s)**\n\n{}",
        rows.len(),
        t.render()
    ))
}

/// `{ "trust": "...", "calibration": {...} | absent }`.
pub(crate) fn trust(v: &Value) -> Option<String> {
    let verdict = v.get("trust").and_then(Value::as_str)?;
    let (glyph, gloss) = match verdict {
        "trusted" => (
            "✓",
            "this judge has been checked against a human and cleared the bar",
        ),
        "untrusted" => (
            "✗",
            "this judge has been checked against a human and did NOT clear the bar",
        ),
        _ => (
            "?",
            "nobody has measured this (rubric, judge) pair — not a failed check, no check. \
             A new rubric version starts here, inheriting nothing",
        ),
    };
    // M32: the verdict may have been measured against an outcome policy's derived labels instead
    // of a person's (asked for with `source=outcome`, or standing in under
    // `LIGHTTRACK_OUTCOME_TRUST=gate`). One suffix says so; "a human" would be false there.
    let from_outcomes = opt_s(v, "label_source").filter(|l| l.starts_with("outcome:"));
    let (shown, gloss) = match from_outcomes {
        Some(src) if verdict != "unknown" => (
            format!("{verdict} (outcome)"),
            gloss.replace("a human", &format!("outcome-derived labels (`{src}`)")),
        ),
        _ => (verdict.to_string(), gloss.to_string()),
    };
    let mut out = format!("{glyph} **{shown}** — {gloss}.\n");
    let Some(c) = v.get("calibration").filter(|c| c.is_object()) else {
        out.push_str("\n_Run `lt-runner calibrate --dataset <id>` to measure it._");
        out.push_str(&outcome_trust_line(v));
        return Some(out);
    };
    let mut t = Table::new(&[
        ("κ", Align::Right),
        ("bar", Align::Right),
        ("n", Align::Right),
        ("Pearson", Align::Right),
        ("MAE", Align::Right),
        ("RMSE", Align::Right),
        ("Judge", Align::Left),
        ("Measured", Align::Left),
    ]);
    t.row(vec![
        format!("{:.3}", opt_f(c, "kappa").unwrap_or(0.0)),
        format!("{:.2}", opt_f(c, "kappa_bar").unwrap_or(0.0)),
        opt_u(c, "n").unwrap_or(0).to_string(),
        format!("{:.3}", opt_f(c, "pearson").unwrap_or(0.0)),
        format!("{:.3}", opt_f(c, "mae").unwrap_or(0.0)),
        format!("{:.3}", opt_f(c, "rmse").unwrap_or(0.0)),
        trunc(s(c, "judge"), 28),
        short_ts(s(c, "created_at")),
    ]);
    out.push('\n');
    out.push_str(&t.render());
    if let Some(line) = v.get("interval").and_then(interval_line) {
        out.push('\n');
        out.push_str(&line);
    }
    // The server's own sentence: the judge is no better, or not shown to be, than a rule with no
    // model on the same labels. Absent when it has beaten the rule.
    if let Some(m) = v.get("baseline").and_then(|b| opt_s(b, "message")) {
        out.push_str(&format!("\n{m}\n"));
    }
    out.push_str(&outcome_trust_line(v));
    Some(out)
}

/// The 95% interval on κ and which side of the bar it is on. A `trusted` verdict whose interval
/// straddles the bar is still trusted; this line says how firmly.
fn interval_line(iv: &Value) -> Option<String> {
    let (lo, hi) = (opt_f(iv, "lo")?, opt_f(iv, "hi")?);
    let mut line = format!("κ 95% interval [{lo:.3}, {hi:.3}] ({})", s(iv, "method"));
    match s(iv, "decided") {
        "undecided" => {
            line.push_str(" — **undecided**: the interval straddles the bar");
            if let Some(n) = opt_u(iv, "labels_to_decide") {
                line.push_str(&format!("; about {n} more labels would decide"));
            }
        }
        "" => {}
        side => line.push_str(&format!(
            " — **decided** ({side}): entirely on one side of the bar"
        )),
    }
    line.push('\n');
    Some(line)
}

/// The same question answered from outcome-derived labels, reported beside the verdict above and
/// never merged into it. Empty when no outcome-sourced calibration exists.
fn outcome_trust_line(v: &Value) -> String {
    let Some(o) = v.get("outcome_trust").filter(|o| o.is_object()) else {
        return String::new();
    };
    let measured = match o.get("calibration") {
        Some(c) if c.is_object() => format!(
            ": κ {:.3} over n={}",
            opt_f(c, "kappa").unwrap_or(0.0),
            opt_u(c, "n").unwrap_or(0)
        ),
        _ => String::new(),
    };
    format!(
        "\nOutcome trust (`{}`): **{}**{measured}\n",
        s(o, "label_source"),
        s(o, "trust")
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_subject_renders_in_the_form_the_filter_accepts() {
        let out = list(&json!({"labels":[{
            "id":"l1","subject":{"type":"event","id":"ev1"},"value":0.9,
            "labeler":"rev@x","created_at":"2026-01-02T03:04:05.000000000Z"
        }]}))
        .expect("rendered");
        assert!(out.contains("event:ev1"), "{out}");
        assert!(out.contains("rev@x"), "{out}");
    }

    #[test]
    fn an_empty_ledger_says_so_rather_than_rendering_an_empty_table() {
        assert!(list(&json!({"labels":[]})).unwrap().contains("No labels"));
        assert!(calibrations(&json!([])).unwrap().contains("unknown"));
    }

    /// `unknown` must read as its own answer, and must never be printed as "untrusted".
    #[test]
    fn unknown_trust_is_explained_as_no_check_rather_than_a_failed_one() {
        let out = trust(&json!({"trust":"unknown"})).expect("rendered");
        assert!(out.contains("unknown"), "{out}");
        assert!(out.contains("no check"), "{out}");
        assert!(!out.contains("untrusted"), "{out}");
        assert!(out.contains("calibrate"), "the fix is named: {out}");
    }

    #[test]
    fn the_interval_says_how_firmly_the_verdict_stands() {
        let base = |interval: Value| {
            json!({
                "trust":"trusted",
                "calibration":{"judge":"anthropic/haiku","kappa":0.65,"kappa_bar":0.6,"n":40,
                               "pearson":0.7,"mae":0.2,"rmse":0.25,
                               "created_at":"2026-01-02T03:04:05.000000000Z"},
                "interval": interval,
            })
        };
        let out = trust(&base(json!({"lo":0.41,"hi":0.84,"decided":"undecided",
                                     "labels_to_decide":880,"method":"bootstrap_by_case"})))
        .expect("rendered");
        assert!(out.contains("[0.410, 0.840]"), "{out}");
        assert!(
            out.contains("**undecided**") && out.contains("about 880 more labels"),
            "{out}"
        );
        let out = trust(&base(json!({"lo":0.62,"hi":0.9,"decided":"trusted",
                                     "method":"bootstrap_by_case"})))
        .expect("rendered");
        assert!(out.contains("**decided** (trusted)"), "{out}");
    }

    /// The no-model baseline is printed in the server's words, and only when it has any.
    #[test]
    fn the_baseline_warning_is_printed_verbatim_and_a_beaten_rule_prints_nothing() {
        let base = |baseline: Value| {
            trust(&json!({
                "trust":"trusted", "baseline": baseline,
                "calibration":{"judge":"anthropic/haiku","kappa":0.807,"kappa_bar":0.6,"n":288,
                               "pearson":0.7,"mae":0.2,"rmse":0.25,
                               "created_at":"2026-01-02T03:04:05.000000000Z"},
            }))
            .expect("rendered")
        };
        let m = "No better than a rule: the `kind` check alone, with no model, scores the same.";
        let out = base(
            json!({"rule":"check:kind","kappa":0.807,"judge_kappa":0.807,"n":288,
                              "standing":"no_better","message":m}),
        );
        assert!(out.contains(m) && out.contains("**trusted**"), "{out}");
        let beaten = base(
            json!({"rule":"check:kind","kappa":0.36,"judge_kappa":0.807,"n":288,
                                 "standing":"beaten"}),
        );
        assert!(!beaten.contains("rule"), "{beaten}");
    }

    #[test]
    fn a_decided_verdict_shows_the_numbers_behind_it() {
        let out = trust(&json!({
            "trust":"untrusted",
            "calibration":{"judge":"anthropic/haiku","kappa":0.12,"kappa_bar":0.6,"n":12,
                           "pearson":0.3,"mae":0.2,"rmse":0.25,
                           "created_at":"2026-01-02T03:04:05.000000000Z"}
        }))
        .expect("rendered");
        assert!(out.contains("untrusted"), "{out}");
        assert!(out.contains("0.120") && out.contains("0.60"), "{out}");
        assert!(out.contains("12"), "the sample size is load-bearing: {out}");
    }

    /// M32: outcome trust is printed beside the human verdict, and a verdict that *is*
    /// outcome-sourced says so instead of claiming a human checked it.
    #[test]
    fn outcome_trust_is_reported_beside_the_verdict_and_named_when_it_is_the_verdict() {
        let record = json!({"judge":"j","kappa":0.572,"kappa_bar":0.6,"n":144,"pearson":0.6,
                            "mae":0.2,"rmse":0.3,"created_at":"2026-12-14T03:04:05.000000000Z",
                            "label_source":"outcome:github-labels@v1"});
        let beside = trust(&json!({
            "trust":"unknown",
            "outcome_trust":{"trust":"untrusted","label_source":"outcome:github-labels@v1",
                             "calibration":record.clone()}
        }))
        .expect("rendered");
        assert!(beside.contains("**unknown**"), "{beside}");
        assert!(
            beside.contains(
                "Outcome trust (`outcome:github-labels@v1`): **untrusted**: κ 0.572 over n=144"
            ),
            "{beside}"
        );

        let standing_in = trust(&json!({
            "trust":"untrusted","label_source":"outcome:github-labels@v1","calibration":record
        }))
        .expect("rendered");
        assert!(
            standing_in.contains("**untrusted (outcome)**"),
            "{standing_in}"
        );
        assert!(!standing_in.contains("against a human"), "{standing_in}");
    }

    /// M32: the history names the label source only once an outcome-sourced row is in it.
    #[test]
    fn the_history_gains_a_labels_column_only_when_a_row_is_outcome_sourced() {
        let human = json!({"judge":"j","kappa":0.8,"kappa_bar":0.6,"n":40,"mae":0.1,
                           "trusted":true,"created_at":"2026-12-01T03:04:05.000000000Z"});
        let derived = json!({"judge":"j","kappa":0.572,"kappa_bar":0.6,"n":144,"mae":0.2,
                             "trusted":false,"created_at":"2026-12-14T03:04:05.000000000Z",
                             "label_source":"outcome:github-labels@v1"});
        let plain = calibrations(&json!([human.clone()])).expect("rendered");
        assert!(!plain.contains("Labels"), "{plain}");
        let mixed = calibrations(&json!([derived, human])).expect("rendered");
        assert!(mixed.contains("Labels"), "{mixed}");
        assert!(mixed.contains("outcome:github-labels@v1"), "{mixed}");
        assert!(mixed.contains("| human"), "{mixed}");
    }
}
