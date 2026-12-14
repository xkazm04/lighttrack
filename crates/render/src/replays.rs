//! `list_replays`, `get_replay` (M32) — recorded traffic re-answered by a candidate.
//!
//! The detail view leads with what the number is and is not: the cohort it was measured on, who
//! scored it and how far that scorer is trusted, then the delta. A field nobody measured prints
//! "not measured" — a self-disagreement floor of 0 and a floor nobody took are different facts.
//! `lt-runner replay` prints this same view of the replay it just ran.

use serde_json::Value;

use crate::md::{f, opt_f, opt_s, s, short_ts, status_glyph, trunc, u, Align, Table};
use crate::replays_also::{also_section, pending};

fn obj<'a>(v: &'a Value, key: &str) -> impl Iterator<Item = (&'a String, &'a Value)> {
    v.get(key).and_then(Value::as_object).into_iter().flatten()
}

pub(crate) fn arr<'a>(v: &'a Value, key: &str) -> impl Iterator<Item = &'a Value> {
    v.get(key).and_then(Value::as_array).into_iter().flatten()
}

/// Score points: a delta of −0.139 is "−13.9 pts".
pub(crate) fn pts(x: f64) -> String {
    format!("{:+.1} pts", x * 100.0)
}

pub(crate) fn transitions(t: &Value) -> String {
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
    let Some(b) = v.get("replay").filter(|b| b.is_object()) else {
        return pending(v);
    };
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

    if b["aa"].as_bool() == Some(true) {
        out.push_str(
            "A/A: the served configuration against itself — the flips below are its own noise.\n",
        );
    }
    if status == "partial" {
        out.push_str(
            "Partial: the cost ceiling stopped the candidate arm before every request was asked; \
             the numbers cover only the requests that were.\n",
        );
    }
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
    if let Some(p) = opt_s(b, "policy") {
        out.push_str(&format!(" · policy `{p}` · no judge involved"));
    }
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
                Some(m) => out.push_str(&format!(" · McNemar p {m:.4}")),
                None => out.push_str(" · McNemar: not measured"),
            }
            match opt_s(p, "source") {
                Some("outcome") => out.push_str(" · anchored to outcomes\n"),
                Some(src) => out.push_str(&format!(" · anchored to {src}s\n")),
                None => out.push('\n'),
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
            "A/A floor: {:.1}% self-disagreement over {} ({})\n",
            f(a, "disagreement") * 100.0,
            u(a, "n"),
            if s(a, "run_id") == s(v, "id") {
                "this run".to_string()
            } else {
                format!("run `{}`", s(a, "run_id"))
            },
        )),
        None => out.push_str("A/A floor: not measured\n"),
    }
    let flips = b.get("flips").unwrap_or(&Value::Null);
    flip_rows(&mut out, "Lost", flips, "lost");
    flip_rows(&mut out, "Gained", flips, "gained");
    also_section(&mut out, b);
    if let Some(c) = opt_s(b, "claim") {
        out.push_str(&format!("\n_{c}._\n"));
    }
    Some(out)
}

#[cfg(test)]
#[path = "replays_tests.rs"]
mod tests;
