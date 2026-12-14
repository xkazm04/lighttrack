//! `list_replays`, `get_replay` (M32) — recorded traffic re-answered by a candidate.
//!
//! The detail view leads with what the number is and is not: the cohort it was measured on, who
//! scored it and how far that scorer is trusted, then the delta. A field nobody measured prints
//! "not measured" — a self-disagreement floor of 0 and a floor nobody took are different facts.
//! `lt-runner replay` prints this same view of the replay it just ran.

use serde_json::Value;

use crate::md::{f, opt_f, opt_s, s, short_ts, status_glyph, trunc, u, Align, Table};

fn obj<'a>(v: &'a Value, key: &str) -> impl Iterator<Item = (&'a String, &'a Value)> {
    v.get(key).and_then(Value::as_object).into_iter().flatten()
}

fn arr<'a>(v: &'a Value, key: &str) -> impl Iterator<Item = &'a Value> {
    v.get(key).and_then(Value::as_array).into_iter().flatten()
}

/// Score points: a delta of −0.139 is "−13.9 pts".
fn pts(x: f64) -> String {
    format!("{:+.1} pts", x * 100.0)
}

fn transitions(t: &Value) -> String {
    format!(
        "{} stable pass · {} stable fail · {} lost · {} gained · {} void",
        u(t, "stable_pass"),
        u(t, "stable_fail"),
        u(t, "lost"),
        u(t, "gained"),
        u(t, "void"),
    )
}

/// `{ "replays": [...] }`, or a bare array.
pub(crate) fn list(v: &Value) -> Option<String> {
    let rows = v
        .get("replays")
        .and_then(Value::as_array)
        .or_else(|| v.as_array())?;
    if rows.is_empty() {
        return Some("_No replays._".to_string());
    }
    let mut t = Table::new(&[
        ("Replay", Align::Left),
        ("Name", Align::Left),
        ("Candidate", Align::Left),
        ("n", Align::Right),
        ("Δ", Align::Right),
        ("p", Align::Right),
        ("Lost", Align::Right),
        ("Gained", Align::Right),
        ("Scored by", Align::Left),
        ("Status", Align::Left),
        ("Started", Align::Left),
    ]);
    for r in rows {
        let tr = r.get("transitions").unwrap_or(&Value::Null);
        t.row(vec![
            s(r, "id").to_string(),
            trunc(s(r, "name"), 24),
            trunc(s(r, "candidate"), 32),
            u(r, "n_cases").to_string(),
            opt_f(r, "delta").map(pts).unwrap_or_else(|| "—".into()),
            opt_f(r, "p")
                .map(|p| format!("{p:.3}"))
                .unwrap_or_else(|| "—".into()),
            u(tr, "lost").to_string(),
            u(tr, "gained").to_string(),
            s(r, "scored_by").to_string(),
            format!("{} {}", status_glyph(s(r, "status")), s(r, "status")),
            short_ts(s(r, "started_at")),
        ]);
    }
    Some(format!("**{} replay(s)**\n\n{}", rows.len(), t.render()))
}

fn flip_rows(out: &mut String, title: &str, flips: &Value, key: &str) {
    let rows: Vec<&Value> = arr(flips, key).collect();
    if rows.is_empty() {
        return;
    }
    out.push_str(&format!("\n**{title}** ({})\n\n", rows.len()));
    for r in rows {
        let also = arr(r, "also").count();
        let more = if also > 0 {
            format!(" (+{also} more with the same input)")
        } else {
            String::new()
        };
        out.push_str(&format!(
            "- `{}`{more} · served {:.2} → candidate {:.2}\n",
            s(r, "event_id"),
            f(r, "served_score"),
            f(r, "candidate_score"),
        ));
        for (label, field) in [
            ("served", "served_answer"),
            ("candidate", "candidate_answer"),
        ] {
            if let Some(a) = opt_s(r, field) {
                out.push_str(&format!(
                    "  - {label}: {}\n",
                    trunc(&a.replace('\n', " "), 240)
                ));
            }
        }
    }
}

/// The `GET /v1/replays/{id}` body: run fields beside the `replay` block.
pub(crate) fn detail(v: &Value) -> Option<String> {
    let b = v.get("replay").filter(|b| b.is_object())?;
    let w = b.get("window").unwrap_or(&Value::Null);
    let cand = b.get("candidate").unwrap_or(&Value::Null);
    let served = b.get("served").unwrap_or(&Value::Null);
    let status = s(b, "status");
    let mut out = format!(
        "**replay** `{}` · {} · {} {status}\n\n",
        s(v, "id"),
        opt_s(v, "name").or(opt_s(w, "name")).unwrap_or("all"),
        status_glyph(status),
    );

    let until = opt_s(w, "until")
        .map(short_ts)
        .unwrap_or_else(|| "now".into());
    out.push_str(&format!(
        "Window {} → {until} · {} sampled ({}) · {} eligible of {}\n",
        short_ts(s(w, "since")),
        u(w, "sampled"),
        s(w, "strategy"),
        u(w, "eligible"),
        u(w, "of"),
    ));
    let refused: Vec<String> = obj(w, "ineligible")
        .map(|(k, n)| format!("{k} {}", n.as_u64().unwrap_or(0)))
        .collect();
    if !refused.is_empty() {
        out.push_str(&format!("Ineligible: {}\n", refused.join(" · ")));
    }
    if u(w, "scrubbed") > 0 {
        out.push_str(&format!(
            "{} sampled input(s) were rewritten by the ingest scrub; the candidate saw the scrubbed text.\n",
            u(w, "scrubbed")
        ));
    }
    out.push_str(&format!(
        "Cohort `{}`\n\n",
        trunc(s(b, "manifest_sha256"), 16)
    ));

    let targets: Vec<String> = obj(served, "targets")
        .map(|(k, n)| format!("{k} ×{}", n.as_u64().unwrap_or(0)))
        .collect();
    out.push_str(&format!(
        "Served: {} · {} generation call(s)\n",
        if targets.is_empty() {
            "—".to_string()
        } else {
            targets.join(", ")
        },
        u(served, "calls"),
    ));
    out.push_str(&format!(
        "Candidate: {} · {} call(s) · ${:.4} · system prompt: {}\n",
        s(cand, "target"),
        u(cand, "calls"),
        f(cand, "cost_usd"),
        match opt_s(cand, "system_prompt_sha256") {
            Some(h) => format!("overridden (`{}`)", trunc(h, 12)),
            None => "each request's own".to_string(),
        },
    ));
    out.push_str(&format!("Scored by: {}", s(b, "scored_by")));
    if let Some(j) = b.get("judge").filter(|j| j.is_object()) {
        out.push_str(&format!(
            " · {} under rubric `{}` · trust: {}",
            s(j, "model"),
            s(j, "rubric_id"),
            opt_s(j, "trust").unwrap_or("not read"),
        ));
        if let Some(src) = opt_s(j, "label_source") {
            out.push_str(&format!(" (labels: {src})"));
        }
        out.push_str(&format!(
            " · {} verdict(s) scored here, {} stored verdict(s) reused, {} identical answer(s)",
            u(j, "calls"),
            u(j, "reused"),
            u(j, "identical"),
        ));
    }
    if let Some(p) = opt_s(b, "policy") {
        out.push_str(&format!(" · policy `{p}`"));
    }
    out.push_str("\n\n");

    match b.get("paired").filter(|p| p.is_object()) {
        Some(p) => {
            let z = opt_f(p, "z")
                .map(|z| format!("{z:.2}"))
                .unwrap_or_else(|| "n/a".into());
            out.push_str(&format!(
                "**Δ {}** (candidate − served) over {} paired request(s) · z {z} · p {:.4}",
                pts(f(p, "delta")),
                u(p, "n"),
                f(p, "p"),
            ));
            match opt_f(p, "mcnemar_p") {
                Some(m) => out.push_str(&format!(" · McNemar p {m:.4}\n")),
                None => out.push_str(" · McNemar: not measured\n"),
            }
        }
        None => out
            .push_str("**Δ not testable**: fewer than two requests have a verdict on both arms.\n"),
    }
    if let (Some(sv), Some(cv)) = (v.get("served"), v.get("candidate")) {
        if let (Some(sm), Some(cm)) = (opt_f(sv, "mean_score"), opt_f(cv, "mean_score")) {
            out.push_str(&format!("Mean score: served {sm:.3} → candidate {cm:.3}\n"));
        }
    }
    out.push_str(&format!(
        "{}\n",
        transitions(b.get("transitions").unwrap_or(&Value::Null))
    ));
    match b.get("aa_floor").filter(|a| a.is_object()) {
        Some(a) => out.push_str(&format!(
            "A/A floor: {:.1}% self-disagreement over {} (run `{}`)\n",
            f(a, "disagreement") * 100.0,
            u(a, "n"),
            s(a, "run_id"),
        )),
        None => out.push_str("A/A floor: not measured\n"),
    }
    let flips = b.get("flips").unwrap_or(&Value::Null);
    flip_rows(&mut out, "Lost", flips, "lost");
    flip_rows(&mut out, "Gained", flips, "gained");
    if let Some(c) = opt_s(b, "claim") {
        out.push_str(&format!("\n_{c}._\n"));
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn replay() -> Value {
        json!({
            "id": "run-c", "name": "triage", "status": "regressed",
            "served": { "run_id": "run-s", "mean_score": 0.9 },
            "candidate": { "run_id": "run-c", "mean_score": 0.7 },
            "replay": {
                "arm": "candidate", "pair_run": "run-s",
                "window": { "since": "2026-12-01T00:00:00.000000000Z", "until": null,
                            "name": "triage", "sampled": 10, "eligible": 12, "of": 20,
                            "ineligible": { "tools": 5, "multi_turn": 3 }, "scrubbed": 2,
                            "strategy": "recent" },
                "manifest_sha256": "0123456789abcdef0123456789abcdef",
                "served": { "targets": { "claude/opus": 10 }, "calls": 0 },
                "candidate": { "target": "claude/sonnet@low", "calls": 10,
                               "system_prompt_sha256": null, "cost_usd": 0.0123 },
                "scored_by": "judge", "policy": null,
                "judge": { "model": "openai/judge-x", "rubric_id": "rub", "trust": "untrusted",
                           "label_source": "outcome:github-labels@v1", "calls": 14, "reused": 4,
                           "identical": 2 },
                "paired": { "n": 10, "delta": -0.2, "z": -2.1, "p": 0.0357, "mcnemar_p": null },
                "transitions": { "stable_pass": 7, "stable_fail": 1, "lost": 2, "gained": 0,
                                 "void": 0 },
                "flips": { "lost": [
                    { "event_id": "ev-1", "also": ["ev-9"], "input_sha256": "x",
                      "served_score": 1.0, "candidate_score": 0.0,
                      "served_answer": "bug", "candidate_answer": "question" }], "gained": [] },
                "aa_floor": null, "status": "regressed",
                "claim": "fixed-set difference over the pinned cohort"
            }
        })
    }

    #[test]
    fn the_detail_says_what_was_measured_and_what_was_not() {
        let md = detail(&replay()).expect("renders");
        for needle in [
            "`run-c`",
            "12 eligible of 20",
            "tools 5",
            "2 sampled input(s) were rewritten",
            "claude/opus ×10 · 0 generation call(s)",
            "each request's own",
            "trust: untrusted (labels: outcome:github-labels@v1)",
            "4 stored verdict(s) reused, 2 identical",
            "**Δ -20.0 pts** (candidate − served) over 10",
            "McNemar: not measured",
            "A/A floor: not measured",
            "2 lost · 0 gained",
            "`ev-1` (+1 more with the same input)",
            "candidate: question",
            "fixed-set difference",
        ] {
            assert!(md.contains(needle), "missing '{needle}' in:\n{md}");
        }
        assert!(
            !md.contains("**Gained**"),
            "an empty flip list prints no heading"
        );
        assert!(detail(&json!({ "id": "x" })).is_none());
    }

    #[test]
    fn a_measured_floor_and_an_untestable_delta_read_differently() {
        let mut v = replay();
        v["replay"]["aa_floor"] = json!({ "run_id": "aa-1", "disagreement": 0.05, "n": 40 });
        v["replay"]["paired"] = Value::Null;
        let md = detail(&v).unwrap();
        assert!(md.contains("A/A floor: 5.0% self-disagreement over 40 (run `aa-1`)"));
        assert!(md.contains("Δ not testable"));
    }

    #[test]
    fn the_list_is_one_row_per_replay() {
        let page = json!({ "replays": [
            { "id": "run-c", "name": "triage", "candidate": "claude/sonnet@low", "n_cases": 10,
              "delta": -0.2, "p": 0.0357, "scored_by": "judge", "status": "regressed",
              "started_at": "2026-12-10T10:00:00.000000000Z",
              "transitions": { "lost": 2, "gained": 0 } },
            { "id": "run-d", "name": "triage", "candidate": "x", "n_cases": 1, "delta": null,
              "p": null, "scored_by": "judge", "status": "no_baseline",
              "started_at": "2026-12-11T10:00:00.000000000Z", "transitions": {} }
        ]});
        let md = list(&page).unwrap();
        assert!(md.contains("**2 replay(s)**"));
        assert!(md.contains("-20.0 pts") && md.contains("0.036") && md.contains("—"));
        assert_eq!(list(&json!({ "replays": [] })).unwrap(), "_No replays._");
    }
}
