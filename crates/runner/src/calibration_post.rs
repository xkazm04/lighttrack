//! Persisting a calibration result (M11): the record first, the reserved-rubric score derived
//! from it.
//!
//! The order is the point. κ history used to live *only* as a `Score` under
//! `lt:calibration:<judge>`, with the metrics packed into `reasoning` as a JSON string — so the one
//! fact that decides whether a judge can be believed was a blob in a free-text column that no gate
//! could query and the previous cycle's κ was recovered by scanning 500 scores client-side.
//!
//! Now the [`CalibrationRecord`] is the fact and the score is a *projection* of it, kept because it
//! is what feeds the API's rolling `score_drop` detector — a degrading κ still rides the existing
//! alert channel, with no parallel alerting built.

use anyhow::Result;
use serde_json::json;

use lighttrack_core::{
    Agreement, CalibrationRecord, JudgeTrustVerdict, Repeatability, RuleBaseline, ScoreKind,
};

use crate::cli::Cli;
use crate::http::{get, post};

/// What a cycle measured, in the shape both writes need.
pub(crate) struct Measured<'a> {
    pub(crate) project: Option<&'a str>,
    pub(crate) rubric_id: Option<&'a str>,
    pub(crate) judge: &'a str,
    pub(crate) dataset_id: Option<&'a str>,
    pub(crate) cost: f64,
    /// `calibrate --repeat`: the judge against itself on this record's verdict.
    pub(crate) repeatability: Option<Repeatability>,
    /// The best rule with no model on the same items.
    pub(crate) baseline: Option<RuleBaseline>,
}

/// Write the record, then the derived score. The record is written first because it is the durable
/// fact: if the score POST fails, trust is still correct and only the alert stream missed a tick.
pub(crate) fn persist(
    cli: &Cli,
    http: &reqwest::blocking::Client,
    m: &Measured,
    a: &Agreement,
    reserved: &str,
) -> Result<CalibrationRecord> {
    let (rec, body) = record_body(m, a)?;
    post(cli, http, "/v1/calibrations", &body)?;
    post_score(cli, http, m, a, reserved)?;
    Ok(rec)
}

/// The record and the `POST /v1/calibrations` body for it, or why nothing may be posted.
fn record_body(m: &Measured, a: &Agreement) -> Result<(CalibrationRecord, serde_json::Value)> {
    // A cycle that measured nothing is not "untrusted"; recording it would make κ=0 the trust fact
    // and the next cycle's drift baseline. The API refuses it too (400).
    if a.n == 0 {
        anyhow::bail!("no pair was measured (n=0) - nothing to record");
    }
    // One class on either side leaves κ undefined; storing 1.0 or 0.0 for it would be a trust fact
    // about nothing. The server refuses it too, from the class counts sent below.
    let Some(mut rec) =
        CalibrationRecord::from_agreement(m.project.unwrap_or_default(), m.judge, m.rubric_id, a)
    else {
        anyhow::bail!(
            "kappa is undefined ({}) - nothing to record",
            a.degenerate.as_deref().unwrap_or("one class")
        );
    };
    rec.dataset_id = m.dataset_id.map(str::to_string);
    if let Some(ev) = rec.evidence.as_mut() {
        ev.repeatability = m.repeatability;
        ev.baseline = m.baseline.clone();
    }
    let mut body = serde_json::to_value(&rec)?;
    if let Some(o) = body.as_object_mut() {
        // Not part of the stored record: the class balance, so the server can re-check that κ was
        // definable instead of believing the runner.
        o.insert("human_pass".into(), json!(a.human_pass));
        o.insert("judge_pass".into(), json!(a.judge_pass));
    }
    // An empty project is the "derive it from the API key" case; sending `""` would be a project id
    // of that name.
    if m.project.is_none() {
        if let Some(o) = body.as_object_mut() {
            o.remove("project_id");
        }
    }
    Ok((rec, body))
}

/// The reserved-rubric `Score`, derived from the same numbers. Kept for the alert path only.
fn post_score(
    cli: &Cli,
    http: &reqwest::blocking::Client,
    m: &Measured,
    a: &Agreement,
    reserved: &str,
) -> Result<()> {
    let kappa = a.cohen_kappa.unwrap_or_default();
    let metrics = json!({
        "kappa": kappa, "pearson": a.pearson, "mae": a.mae, "rmse": a.rmse, "bias": a.bias,
        "agreement_rate": a.agreement_rate, "human_pass_rate": a.human_pass_rate,
        "judge_pass_rate": a.judge_pass_rate, "n": a.n, "threshold": a.threshold,
        "kappa_bar": a.kappa_bar, "trusted": a.trusted, "judge_cost_usd": m.cost,
    });
    let mut body = json!({
        "rubric": reserved,
        // A calibration probe measures the *judge*, not the product. Typing it keeps it out of
        // every quality rollup that would otherwise average it in with real verdicts.
        "kind": ScoreKind::Calibration.as_str(),
        "value": kappa,
        "max": 1.0,
        "pass": a.trusted,
        "reasoning": metrics.to_string(),
        "scored_by": m.judge,
        "cost_usd": m.cost,
    });
    if let Some(r) = m.rubric_id {
        body["rubric_id"] = json!(r);
    }
    if let Some(pr) = m.project {
        body["project_id"] = json!(pr);
    }
    post(cli, http, "/v1/scores", &body)?;
    Ok(())
}

/// The previous cycle's κ for this exact `(rubric, judge)` pair.
///
/// One indexed lookup, replacing a scan of the newest 500 scores for a reserved rubric name — which
/// silently returned `None` (i.e. "no baseline, nothing has drifted") the moment a busy project
/// pushed the last calibration off the end of that page.
///
/// Best-effort: a read failure ⇒ `None`, so a transient API blip does not abort the cycle.
pub(crate) fn previous_kappa(
    cli: &Cli,
    http: &reqwest::blocking::Client,
    project: Option<&str>,
    rubric_id: Option<&str>,
    judge: &str,
) -> Option<f64> {
    let mut path = format!("/v1/judges/trust?judge={}", urlencode(judge));
    if let Some(p) = project {
        path.push_str(&format!("&project={}", urlencode(p)));
    }
    if let Some(r) = rubric_id {
        path.push_str(&format!("&rubric_id={}", urlencode(r)));
    }
    let v: JudgeTrustVerdict = get(cli, http, &path).ok()?;
    v.calibration.map(|c| c.kappa)
}

/// Percent-encode a query value. A judge is `provider/model` and a rubric id is caller-chosen, so
/// neither can be pasted into a query string raw.
pub(crate) fn urlencode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            other => format!("%{other:02X}"),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A judge is `provider/model`; pasted raw, the `/` would land in the query string as a path
    /// character and the lookup would silently miss.
    /// The guard fires before any network call, so a dead base URL proves nothing was posted.
    #[test]
    fn an_empty_measurement_is_never_posted() {
        use clap::Parser;
        let cli = Cli::parse_from(["lt-runner", "--base", "http://127.0.0.1:9", "serve"]);
        let http = reqwest::blocking::Client::new();
        let m = Measured {
            project: None,
            rubric_id: None,
            judge: "anthropic/haiku",
            dataset_id: None,
            cost: 0.0,
            repeatability: None,
            baseline: None,
        };
        let a = lighttrack_core::agreement(&[], 0.7, 0.6);
        let err = persist(&cli, &http, &m, &a, "lt:calibration:x").unwrap_err();
        assert!(err.to_string().contains("n=0"), "{err}");
    }

    #[test]
    fn a_one_class_measurement_is_never_posted() {
        use clap::Parser;
        let cli = Cli::parse_from(["lt-runner", "--base", "http://127.0.0.1:9", "serve"]);
        let http = reqwest::blocking::Client::new();
        let m = Measured {
            project: None,
            rubric_id: None,
            judge: "anthropic/haiku",
            dataset_id: None,
            cost: 0.0,
            repeatability: None,
            baseline: None,
        };
        // n=1 and an all-pass set: κ is undefined, so nothing may reach the (dead) API.
        for pairs in [vec![(0.9, 0.9)], vec![(0.9, 0.9), (0.8, 0.8), (0.95, 0.9)]] {
            let a = lighttrack_core::agreement(&pairs, 0.7, 0.6);
            let err = persist(&cli, &http, &m, &a, "lt:calibration:x").unwrap_err();
            assert!(err.to_string().contains("undefined"), "{err}");
        }
    }

    /// `--repeat` and the no-model baseline land in the posted record's evidence, beside the class
    /// counts.
    #[test]
    fn repeatability_and_the_baseline_ride_in_the_posted_evidence() {
        let pairs: Vec<(f64, f64)> = (0..40)
            .map(|i| if i % 2 == 0 { (0.9, 0.9) } else { (0.1, 0.2) })
            .collect();
        let a = lighttrack_core::agreement(&pairs, 0.7, 0.6);
        let rep = Repeatability {
            repeats: 3,
            items: 40,
            flipped: 5,
            flip_rate: 0.125,
        };
        let mut m = Measured {
            project: None,
            rubric_id: None,
            judge: "anthropic/haiku",
            dataset_id: None,
            cost: 0.0,
            repeatability: Some(rep),
            baseline: None,
        };
        let (rec, body) = record_body(&m, &a).unwrap();
        assert_eq!(rec.evidence.unwrap().repeatability, Some(rep));
        assert_eq!(body["evidence"]["repeatability"]["flipped"], 5);
        assert_eq!(body["evidence"]["repeatability"]["repeats"], 3);
        assert!(body.get("project_id").is_none());
        assert!(body["evidence"].get("baseline").is_none(), "{body}");
        // Unmeasured: the key is absent, not null.
        m.repeatability = None;
        m.baseline = Some(RuleBaseline {
            rule: "check:kind".into(),
            kappa: 0.8,
            judge_kappa: 1.0,
            lo: None,
            hi: None,
            n: 40,
        });
        let (rec, body) = record_body(&m, &a).unwrap();
        assert!(body["evidence"].get("repeatability").is_none(), "{body}");
        assert_eq!(body["evidence"]["baseline"]["rule"], "check:kind", "{body}");
        assert_eq!(rec.evidence.unwrap().baseline, m.baseline);
    }

    #[test]
    fn query_values_are_encoded() {
        assert_eq!(urlencode("anthropic/haiku"), "anthropic%2Fhaiku");
        assert_eq!(urlencode("rb-1_2.3~x"), "rb-1_2.3~x");
        assert_eq!(urlencode("a b&c=d"), "a%20b%26c%3Dd");
    }
}
