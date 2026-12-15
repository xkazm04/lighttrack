//! What a client may add to a posted record's evidence on `POST /v1/calibrations`:
//! `repeatability`, the judge against itself (`lt-runner calibrate --repeat N`), and `baseline`, the
//! best rule with no model on the same labels.
//!
//! The server replaces a posted record's evidence with the class counts it can check, so these
//! client-reported fields are carried across explicitly - validated, then kept as sent. Neither
//! touches `trusted`: both say how to read a κ, and the rule reads only κ, n and the class balance.

use lighttrack_core::{CalibrationEvidence, Repeatability};

use crate::error::ApiError;

/// Fewest / most runs `--repeat` takes; the server holds a claim to the same range.
const REPEATS: std::ops::RangeInclusive<u32> = 2..=10;

/// Why a reported repeatability cannot be stored, or `None`.
pub(crate) fn refusal(r: &Repeatability, n: u32) -> Option<String> {
    if !REPEATS.contains(&r.repeats) {
        return Some(format!(
            "repeatability.repeats must be within {}..={} (got {})",
            REPEATS.start(),
            REPEATS.end(),
            r.repeats
        ));
    }
    if r.items == 0 || r.items > n {
        return Some(format!(
            "repeatability.items must be within 1..=n ({n}); got {}",
            r.items
        ));
    }
    if r.flipped > r.items {
        return Some(format!(
            "repeatability.flipped ({}) exceeds items ({})",
            r.flipped, r.items
        ));
    }
    let expect = f64::from(r.flipped) / f64::from(r.items);
    if !r.flip_rate.is_finite() || (r.flip_rate - expect).abs() > 1e-6 {
        return Some(format!(
            "repeatability.flip_rate must be flipped / items ({expect:.6}); got {}",
            r.flip_rate
        ));
    }
    None
}

/// Put what the client `sent` on the evidence the server rebuilt. Without class counts there is no
/// evidence to carry it on, and inventing a zero-count one would rewrite "never reported" as
/// "0 pass / 0 fail" - so that combination is refused rather than silently dropped.
pub(crate) fn carry(
    sent: Option<CalibrationEvidence>,
    rebuilt: Option<CalibrationEvidence>,
    n: u32,
) -> Result<Option<CalibrationEvidence>, ApiError> {
    let (repeatability, baseline) = sent.map_or((None, None), |e| (e.repeatability, e.baseline));
    let why = repeatability
        .as_ref()
        .and_then(|r| refusal(r, n))
        .or_else(|| baseline.as_ref().and_then(|b| b.refusal(n)));
    if let Some(why) = why {
        return Err(ApiError::bad_request(why));
    }
    let field = match (&repeatability, &baseline) {
        (None, None) => return Ok(rebuilt),
        (Some(_), _) => "repeatability",
        (None, Some(_)) => "baseline",
    };
    match rebuilt {
        Some(e) => Ok(Some(CalibrationEvidence {
            repeatability,
            baseline,
            ..e
        })),
        None => Err(ApiError::bad_request(format!(
            "evidence.{field} needs the class counts (human_pass, judge_pass) it rides beside"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::StatusCode;
    use serde_json::{json, Value};

    use crate::redact::Redactor;
    use crate::tests_ingest::setup;

    fn rep(repeats: u32, items: u32, flipped: u32, flip_rate: f64) -> Repeatability {
        Repeatability {
            repeats,
            items,
            flipped,
            flip_rate,
        }
    }

    #[test]
    fn ranges_are_checked() {
        assert_eq!(refusal(&rep(3, 40, 5, 0.125), 40), None);
        assert_eq!(refusal(&rep(10, 1, 0, 0.0), 40), None);
        assert!(refusal(&rep(1, 40, 5, 0.125), 40).is_some(), "one run");
        assert!(refusal(&rep(11, 40, 5, 0.125), 40).is_some());
        assert!(refusal(&rep(3, 0, 0, 0.0), 40).is_some(), "no items");
        assert!(
            refusal(&rep(3, 41, 5, 5.0 / 41.0), 40).is_some(),
            "more than n"
        );
        assert!(
            refusal(&rep(3, 4, 5, 1.25), 40).is_some(),
            "flipped > items"
        );
        assert!(refusal(&rep(3, 40, 5, 0.5), 40).is_some(), "rate disagrees");
        assert!(refusal(&rep(3, 40, 5, f64::NAN), 40).is_some());
    }

    async fn call(
        app: &axum::Router,
        method: &str,
        uri: &str,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        use axum::body::{to_bytes, Body};
        use axum::http::Request;
        use tower::ServiceExt;
        let req = Request::builder()
            .method(method)
            .uri(uri)
            .header("authorization", "Bearer admin-secret")
            .header("content-type", "application/json")
            .body(body.map_or_else(Body::empty, |b| Body::from(b.to_string())))
            .unwrap();
        let resp = app.clone().oneshot(req).await.unwrap();
        let status = resp.status();
        let bytes = to_bytes(resp.into_body(), usize::MAX).await.unwrap();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }

    fn record(evidence: Value) -> Value {
        json!({
            "project_id": "p1", "judge": "anthropic/haiku", "rubric_id": "rb1",
            "kappa": 0.8, "pearson": 0.7, "mae": 0.1, "rmse": 0.2, "n": 40, "kappa_bar": 0.6,
            "trusted": false, "human_pass": 20, "judge_pass": 19, "evidence": evidence,
        })
    }

    /// Sent by the runner, kept by the server, returned on the write and on the ledger read.
    #[tokio::test]
    async fn repeatability_round_trips_through_the_api() {
        let (state, _s) = setup(Redactor::off());
        let app = crate::build_router(state);
        let sent = json!({"repeats": 3, "items": 40, "flipped": 5, "flip_rate": 0.125});
        let ev = json!({
            "human_pass": 0, "human_fail": 0, "judge_pass": 0, "judge_fail": 0,
            "repeatability": sent,
        });
        let (st, v) = call(&app, "POST", "/v1/calibrations", Some(record(ev))).await;
        assert_eq!(st, StatusCode::OK, "{v}");
        assert_eq!(v["evidence"]["repeatability"], sent, "{v}");
        // The counts are still the server's, from human_pass/judge_pass - not the body's zeros.
        assert_eq!(v["evidence"]["human_pass"], 20, "{v}");
        assert_eq!(
            v["trusted"], true,
            "a flip rate does not change the trust rule: {v}"
        );

        let (st, list) = call(&app, "GET", "/v1/calibrations?project=p1", None).await;
        assert_eq!(st, StatusCode::OK, "{list}");
        assert_eq!(
            list["calibrations"][0]["evidence"]["repeatability"], sent,
            "{list}"
        );

        // Unmeasured: the key is absent, not null.
        let (_, v) = call(&app, "POST", "/v1/calibrations", Some(record(Value::Null))).await;
        assert!(v["evidence"].get("repeatability").is_none(), "{v}");
    }

    /// The runner's baseline, kept as sent and read back with its sentence; `trusted` ignores it.
    #[tokio::test]
    async fn a_client_baseline_round_trips_and_a_bad_one_is_a_400() {
        let (state, _s) = setup(Redactor::off());
        let app = crate::build_router(state);
        let ev = |extra: Value| {
            let mut e = json!({"human_pass": 0, "human_fail": 0, "judge_pass": 0, "judge_fail": 0});
            e.as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            e
        };
        let good = json!({"rule": "check:kind", "kappa": 0.9, "judge_kappa": 0.8,
                          "lo": -0.3, "hi": 0.1, "n": 40});
        let rep = json!({"repeats": 3, "items": 40, "flipped": 5, "flip_rate": 0.125});
        let both = ev(json!({"baseline": good, "repeatability": rep}));
        let (st, v) = call(&app, "POST", "/v1/calibrations", Some(record(both))).await;
        assert_eq!(st, StatusCode::OK, "{v}");
        assert_eq!(v["evidence"]["baseline"], good, "{v}");
        assert_eq!(v["evidence"]["repeatability"], rep, "{v}");
        assert_eq!(v["trusted"], true, "a baseline never decides trust: {v}");

        let uri = "/v1/judges/trust?project=p1&judge=anthropic/haiku&rubric_id=rb1";
        let (_, t) = call(&app, "GET", uri, None).await;
        assert_eq!(t["trust"], "trusted", "{t}");
        assert_eq!(t["baseline"]["standing"], "no_better", "{t}");
        let m = t["baseline"]["message"].as_str().unwrap();
        assert!(
            !m.contains("hide_expected"),
            "no rubric is stored here, so nothing is said about its setting: {m}"
        );

        for (k, bad) in [
            ("kappa", json!(1.5)),
            ("n", json!(41)),
            ("n", json!(0)),
            ("lo", json!(0.5)),
            ("rule", json!(" ")),
        ] {
            let mut b = good.clone();
            b[k] = bad;
            let body = record(ev(json!({ "baseline": b })));
            let (st, v) = call(&app, "POST", "/v1/calibrations", Some(body)).await;
            assert_eq!(st, StatusCode::BAD_REQUEST, "{k}: {v}");
            assert!(v.to_string().contains("baseline."), "{v}");
        }
        let mut no_counts = record(ev(json!({ "baseline": good })));
        no_counts.as_object_mut().unwrap().remove("human_pass");
        let (st, v) = call(&app, "POST", "/v1/calibrations", Some(no_counts)).await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "{v}");
        assert!(v.to_string().contains("class counts"), "{v}");
    }

    #[tokio::test]
    async fn an_impossible_repeatability_or_one_without_counts_is_a_400() {
        let (state, _s) = setup(Redactor::off());
        let app = crate::build_router(state);
        let bad = json!({"human_pass": 0, "human_fail": 0, "judge_pass": 0, "judge_fail": 0,
            "repeatability": {"repeats": 3, "items": 40, "flipped": 50, "flip_rate": 1.25}});
        let (st, v) = call(&app, "POST", "/v1/calibrations", Some(record(bad))).await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "{v}");

        let ok = json!({"human_pass": 0, "human_fail": 0, "judge_pass": 0, "judge_fail": 0,
            "repeatability": {"repeats": 3, "items": 40, "flipped": 5, "flip_rate": 0.125}});
        let mut no_counts = record(ok);
        let o = no_counts.as_object_mut().unwrap();
        o.remove("human_pass");
        o.remove("judge_pass");
        let (st, v) = call(&app, "POST", "/v1/calibrations", Some(no_counts)).await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "{v}");
    }
}
