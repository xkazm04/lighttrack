//! The Judge Card: what one judge's agreement with the maintainers is, as the user's own server
//! measured it. A recording that compares several judges over the same answers gets one card each
//! and then the `compare` line.

use anyhow::Result;
use serde_json::Value;

use super::aggregate::TRIAGE_DIM;
use super::bodies;
use super::compare::comparison;
use super::pack::Pack;
use super::pack_judges::Repeatability;

/// One judge as `lt demo` measured it.
pub(crate) struct JudgeResult<'a> {
    pub(crate) judge: &'a str,
    /// `None` for a /1 recording: one judge, no label.
    pub(crate) label: Option<&'a str>,
    pub(crate) rubric: &'a str,
    pub(crate) rubric_id: String,
    pub(crate) computed: Result<Value>,
    pub(crate) trust: Result<Value>,
    pub(crate) repeatability: Option<&'a Repeatability>,
}

/// Every judge's card, then — when there are several — the comparison line.
pub(crate) fn cards(pack: &Pack, judges: &[JudgeResult]) -> String {
    let labeler = bodies::labeler(&pack.case.repo);
    let mut out: Vec<String> = judges
        .iter()
        .map(|j| {
            judge_card(&CardInput {
                title: j.label,
                judge: j.judge,
                rubric: j.rubric,
                rubric_id: &j.rubric_id,
                labeler: &labeler,
                recorded_at: &pack.recording.recorded_at,
                version: &pack.recording.version,
                sha: &pack.recording.sha,
                computed: j.computed.as_ref().map_err(|e| format!("{e:#}")),
                trust: j.trust.as_ref().map_err(|e| format!("{e:#}")),
                recorded_flips: j.repeatability,
            })
        })
        .collect();
    if let Some(line) = comparison(judges) {
        out.push(format!("{line}\n"));
    }
    out.join("\n")
}

pub(crate) struct CardInput<'a> {
    /// The judge's label when the recording compares several (`Judge Card - <label>`).
    pub(crate) title: Option<&'a str>,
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
    /// The recording's own repeatability measurement, shown when the server record carries none.
    pub(crate) recorded_flips: Option<&'a Repeatability>,
}

pub(crate) fn judge_card(c: &CardInput) -> String {
    let mut out = match c.title {
        Some(t) => format!("Judge Card - {t}\n"),
        None => String::from("Judge Card\n"),
    };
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
    let mut server_flips = None;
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
            if let Some(line) = baseline_line(t) {
                kv("baseline", line);
            }
            server_flips = rec.and_then(flips_line);
        }
        Err(why) => kv("trusted?", format!("unknown: {why}")),
    }
    // Only when `calibrate --repeat` measured it: an absent floor is not a 0% one.
    let recorded = c
        .recorded_flips
        .map(|r| flips_text(r.flip_rate, r.flipped, r.items, r.repeats, "; recorded"));
    if let Some(line) = server_flips.or(recorded) {
        kv("flips", line);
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

/// The best rule with no model on the same labels, as the trust answer words it. Absent from an
/// older server's answer, and when there were too few pairs.
fn baseline_line(t: &Value) -> Option<String> {
    let b = t.get("baseline")?;
    if let Some(m) = b.get("message").and_then(Value::as_str) {
        return Some(m.to_string());
    }
    let (rule, k) = (b.get("rule")?.as_str()?, b.get("kappa")?.as_f64()?);
    Some(format!("beats the rule `{rule}` ({k:.2})"))
}

/// The judge against itself, from a trust answer's `calibration.evidence.repeatability`.
fn flips_line(rec: &Value) -> Option<String> {
    let r = rec.get("evidence")?.get("repeatability")?;
    let (flipped, items) = (r.get("flipped")?.as_u64()?, r.get("items")?.as_u64()?);
    let rate = r.get("flip_rate")?.as_f64()?;
    let repeats = r.get("repeats")?.as_u64()?;
    Some(flips_text(rate, flipped, items, repeats, ""))
}

fn flips_text(rate: f64, flipped: u64, items: u64, repeats: u64, note: &str) -> String {
    format!(
        "{:.0}% ({flipped}/{items} items flipped over {repeats} runs{note})",
        rate * 100.0
    )
}

fn date(ts: &str) -> &str {
    ts.get(..10).unwrap_or(ts)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn the_card_names_kappa_provenance_and_why_untrusted() {
        let computed = json!({"metrics": {"n": 6, "human_pass": 4, "human_fail": 2, "judge_pass": 5, "judge_fail": 1}});
        let trust = json!({
            "trust": "untrusted",
            "reasons": ["insufficient_n: 6 < 30"],
            "calibration": {"kappa": 0.5714, "provenance": "server_computed"}
        });
        let card = judge_card(&CardInput {
            title: None,
            judge: "anthropic/claude-fable-5-2",
            rubric: "k8s-issue-triage",
            rubric_id: "r1",
            labeler: "maintainers@kubernetes/kubernetes",
            recorded_at: "2026-12-10T09:30:00Z",
            version: "0.0.7",
            sha: "abc1234",
            computed: Ok(&computed),
            trust: Ok(&trust),
            recorded_flips: None,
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
        assert!(!card.contains("baseline"), "unmeasured: {card}");
    }

    #[test]
    fn the_baseline_line_is_the_servers_sentence_or_the_rule_that_was_beaten() {
        let line = |b: Value| baseline_line(&json!({ "trust": "trusted", "baseline": b }));
        let warned = json!({"rule": "check:kind", "kappa": 0.807, "judge_kappa": 0.807, "n": 288,
                            "standing": "no_better", "message": "No better than a rule: x"});
        assert_eq!(line(warned).as_deref(), Some("No better than a rule: x"));
        let beaten = json!({"rule": "check:kind", "kappa": 0.36, "judge_kappa": 0.8, "n": 288,
                            "standing": "beaten"});
        assert_eq!(
            line(beaten).as_deref(),
            Some("beats the rule `check:kind` (0.36)")
        );
        assert_eq!(baseline_line(&json!({ "trust": "unknown" })), None);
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
            title: None,
            judge: "openai/gpt-5",
            rubric: "k8s-issue-triage",
            rubric_id: "r1",
            labeler: "maintainers",
            recorded_at: "2026-12-14T09:30:00Z",
            version: "0.0.10",
            sha: "abc1234",
            computed: Ok(&computed),
            trust: Ok(&trust),
            recorded_flips: None,
        });
        assert!(
            card.contains("  flips       12% (3/25 items flipped over 3 runs)\n"),
            "{card}"
        );
    }

    #[test]
    fn a_compared_judge_is_titled_by_its_label_and_shows_the_recorded_flips() {
        let computed = json!({"metrics": {"n": 36}});
        let trust = json!({"trust": "untrusted", "calibration": {"kappa": 0.7, "provenance": "server_computed"}});
        let rep = Repeatability {
            repeats: 3,
            items: 36,
            flipped: 2,
            flip_rate: 0.056,
        };
        let card = judge_card(&CardInput {
            title: Some("reads the issue only"),
            judge: "anthropic/claude-fable-5-2",
            rubric: "k8s-issue-triage-lab2",
            rubric_id: "r1",
            labeler: "maintainers",
            recorded_at: "2026-12-14T09:30:00Z",
            version: "0.0.10",
            sha: "abc1234",
            computed: Ok(&computed),
            trust: Ok(&trust),
            recorded_flips: Some(&rep),
        });
        assert!(
            card.starts_with("Judge Card - reads the issue only\n"),
            "{card}"
        );
        assert!(
            card.contains("  flips       6% (2/36 items flipped over 3 runs; recorded)\n"),
            "{card}"
        );
    }
}
