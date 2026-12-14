//! What `lt demo` prints: the target matrix, the Judge Card, and where to go next. Plain aligned
//! text — none of `lighttrack-render`'s endpoint renderers has this shape, and its table builder is
//! private to that crate.

use serde_json::Value;

use super::aggregate::{TargetAgg, TRIAGE_DIM};

pub(crate) fn matrix(aggs: &[TargetAgg]) -> String {
    let head = [
        "target",
        "n",
        "pass rate",
        "kind acc",
        "triage_correct judge/maint",
        "p50 ms",
        "$",
    ];
    let rows: Vec<[String; 7]> = aggs
        .iter()
        .map(|a| {
            [
                a.target.clone(),
                a.n.to_string(),
                pct(a.pass_rate),
                pct(a.kind_acc),
                format!(
                    "{} / {:.2}",
                    a.triage_judge.map_or("-".into(), |j| format!("{j:.2}")),
                    a.triage_maint
                ),
                a.p50_ms.map_or("-".into(), |p| p.to_string()),
                cost(a),
            ]
        })
        .collect();
    let mut w: Vec<usize> = head.iter().map(|h| h.chars().count()).collect();
    for r in &rows {
        for (i, c) in r.iter().enumerate() {
            w[i] = w[i].max(c.chars().count());
        }
    }
    let line = |cells: Vec<&str>| {
        let parts: Vec<String> = cells
            .iter()
            .enumerate()
            // The target names its row; every other column is a number and reads right-aligned.
            .map(|(i, c)| match i {
                0 => format!("{c:<width$}", width = w[i]),
                _ => format!("{c:>width$}", width = w[i]),
            })
            .collect();
        format!("  {}\n", parts.join("  ").trim_end())
    };
    let mut out = line(head.to_vec());
    let rule: Vec<String> = w.iter().map(|n| "-".repeat(*n)).collect();
    out.push_str(&line(rule.iter().map(String::as_str).collect()));
    for r in &rows {
        out.push_str(&line(r.iter().map(String::as_str).collect()));
    }
    out
}

fn pct(x: f64) -> String {
    format!("{:.0}%", x * 100.0)
}

/// `$` total, `unpriced` when no case carried a cost, and the unpriced count beside a partial total
/// so a sum over some cases never reads as the price of all of them.
fn cost(a: &TargetAgg) -> String {
    match (a.cost_usd, a.unpriced) {
        (None, _) => "unpriced".into(),
        (Some(c), 0) => format!("{c:.4}"),
        (Some(c), k) => format!("{c:.4} (+{k} unpriced)"),
    }
}

pub(crate) struct CardInput<'a> {
    pub(crate) judge: &'a str,
    pub(crate) rubric: &'a str,
    pub(crate) rubric_id: &'a str,
    pub(crate) labeler: &'a str,
    pub(crate) recorded_at: &'a str,
    pub(crate) version: &'a str,
    pub(crate) sha: &'a str,
    /// The `/v1/calibrations/compute` answer, or why there is none.
    pub(crate) computed: Result<&'a Value, String>,
    /// The `/v1/judges/trust` answer for the same key, or why there is none.
    pub(crate) trust: Result<&'a Value, String>,
}

pub(crate) fn judge_card(c: &CardInput) -> String {
    let mut out = String::from("Judge Card\n");
    let mut kv = |k: &str, v: String| out.push_str(&format!("  {k:<11} {v}\n"));
    kv("judge", c.judge.to_string());
    kv(
        "measured",
        format!("{TRIAGE_DIM} on rubric {} ({})", c.rubric, c.rubric_id),
    );
    match &c.computed {
        Ok(v) => {
            let m = &v["metrics"];
            let n = |k: &str| m.get(k).and_then(Value::as_u64).unwrap_or(0);
            kv(
                "n",
                format!(
                    "{} pairs (maintainers pass {} / fail {}; judge pass {} / fail {})",
                    n("n"),
                    n("human_pass"),
                    n("human_fail"),
                    n("judge_pass"),
                    n("judge_fail")
                ),
            );
        }
        Err(why) => kv("n", format!("not measured: {why}")),
    }
    match &c.trust {
        Ok(t) => {
            let rec = t.get("calibration");
            let field = |k: &str| rec.and_then(|r| r.get(k));
            kv(
                "kappa",
                match field("kappa").and_then(Value::as_f64) {
                    Some(k) => format!(
                        "{k:.3}  (provenance: {})",
                        field("provenance").and_then(Value::as_str).unwrap_or("?")
                    ),
                    None => "undefined (nothing measurable)".into(),
                },
            );
            let verdict = t.get("trust").and_then(Value::as_str).unwrap_or("unknown");
            let reasons: Vec<&str> = t
                .get("reasons")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect();
            let why = match (verdict, reasons.is_empty()) {
                ("trusted", _) => "yes — cleared the bar on enough pairs of each class".to_string(),
                (v, true) => format!("no ({v})"),
                (v, false) => format!("no ({v}) — {}", reasons.join("; ")),
            };
            kv("trusted?", why);
            // Only when `calibrate --repeat` measured it: an absent floor is not a 0% one.
            if let Some(line) = rec.and_then(flips_line) {
                kv("flips", line);
            }
        }
        Err(why) => kv("trusted?", format!("unknown: {why}")),
    }
    kv("labeler", c.labeler.to_string());
    kv(
        "provenance",
        format!(
            "recorded on {} with LightTrack {} ({})",
            date(c.recorded_at),
            c.version,
            c.sha
        ),
    );
    out
}

/// The judge against itself, from a trust answer's `calibration.evidence.repeatability`.
fn flips_line(rec: &Value) -> Option<String> {
    let r = rec.get("evidence")?.get("repeatability")?;
    let (flipped, items) = (r.get("flipped")?.as_u64()?, r.get("items")?.as_u64()?);
    let rate = r.get("flip_rate")?.as_f64()?;
    let repeats = r.get("repeats")?.as_u64()?;
    Some(format!(
        "{:.0}% ({flipped}/{items} items flipped over {repeats} runs)",
        rate * 100.0
    ))
}

fn date(ts: &str) -> &str {
    ts.get(..10).unwrap_or(ts)
}

pub(crate) fn next_steps(
    base: &str,
    project: &str,
    judge: &str,
    rubric_id: &str,
    bench_id: &str,
) -> String {
    let viewer = crate::ui::viewer_url(base);
    format!(
        "Next:\n  \
         View it: {viewer}\n  \
         see it     lt --base {base} judges trust {judge} --project {project} --rubric-id {rubric_id} --dimension {TRIAGE_DIM}\n             \
         lt --base {base} events --project {project}   |   MCP (lt-mcp): get_judge_trust, get_benchmark_runs\n  \
         re-judge   lt-runner --base {base} bench --benchmark {bench_id}\n             \
         (live: regenerates every target's answers and judges them with {judge} — real model calls, real cost)\n"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn agg(target: &str, cost: Option<f64>, unpriced: usize) -> TargetAgg {
        TargetAgg {
            target: target.into(),
            n: 3,
            mean_overall: 0.7,
            pass_rate: 2.0 / 3.0,
            kind_acc: 1.0,
            triage_judge: Some(0.67),
            triage_maint: 0.5,
            p50_ms: Some(2100),
            p95_ms: Some(2500),
            cost_usd: cost,
            unpriced,
            tokens: 0,
        }
    }

    #[test]
    fn the_matrix_says_unpriced_rather_than_zero() {
        let m = matrix(&[
            agg("claude/opus@low", Some(0.009), 0),
            agg("codex/gpt-5@low", None, 3),
            agg("mixed", Some(0.001), 1),
        ]);
        assert!(m.contains("unpriced") && !m.contains("0.0000"), "{m}");
        assert!(
            m.contains("0.0090") && m.contains("67%") && m.contains("0.67 / 0.50"),
            "{m}"
        );
        assert!(m.contains("0.0010 (+1 unpriced)"), "{m}");
        let widths: Vec<usize> = m.lines().take(2).map(|l| l.chars().count()).collect();
        assert_eq!(widths[0], widths[1], "header and rule align:\n{m}");
    }

    #[test]
    fn next_opens_with_the_viewer_url() {
        let n = next_steps("http://127.0.0.1:8787/", "demo-triage", "j", "r1", "b1");
        let mut lines = n.lines();
        assert_eq!(lines.next(), Some("Next:"));
        assert_eq!(lines.next(), Some("  View it: http://127.0.0.1:8787/ui/"));
        assert!(n.contains("re-judge   lt-runner"), "{n}");
    }

    #[test]
    fn the_card_names_kappa_provenance_and_why_untrusted() {
        let computed = json!({"metrics": {"n": 6, "human_pass": 4, "human_fail": 2, "judge_pass": 5, "judge_fail": 1}});
        let trust = json!({
            "trust": "untrusted",
            "reasons": ["insufficient_n: 6 < 30"],
            "calibration": {"kappa": 0.5714, "provenance": "server_computed"}
        });
        let card = judge_card(&CardInput {
            judge: "anthropic/claude-fable-5-2",
            rubric: "k8s-issue-triage",
            rubric_id: "r1",
            labeler: "maintainers@kubernetes/kubernetes",
            recorded_at: "2026-12-10T09:30:00Z",
            version: "0.0.7",
            sha: "abc1234",
            computed: Ok(&computed),
            trust: Ok(&trust),
        });
        assert!(
            card.contains("0.571  (provenance: server_computed)"),
            "{card}"
        );
        assert!(card.contains("6 pairs"), "{card}");
        assert!(card.contains("insufficient_n"), "{card}");
        assert!(
            card.contains("recorded on 2026-12-10 with LightTrack 0.0.7 (abc1234)"),
            "{card}"
        );
        assert!(!card.contains("flips"), "unmeasured: no Flips line: {card}");
    }

    #[test]
    fn the_card_prints_flips_only_when_repeatability_was_measured() {
        let computed = json!({"metrics": {"n": 40}});
        let trust = json!({
            "trust": "trusted",
            "calibration": {"kappa": 0.8, "provenance": "client_claimed", "evidence": {
                "human_pass": 20, "human_fail": 20, "judge_pass": 19, "judge_fail": 21,
                "repeatability": {"repeats": 3, "items": 25, "flipped": 3, "flip_rate": 0.12}
            }}
        });
        let card = judge_card(&CardInput {
            judge: "openai/gpt-5",
            rubric: "k8s-issue-triage",
            rubric_id: "r1",
            labeler: "maintainers",
            recorded_at: "2026-12-14T09:30:00Z",
            version: "0.0.10",
            sha: "abc1234",
            computed: Ok(&computed),
            trust: Ok(&trust),
        });
        assert!(
            card.contains("  flips       12% (3/25 items flipped over 3 runs)\n"),
            "{card}"
        );
    }
}
