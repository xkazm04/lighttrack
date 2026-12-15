//! The one line after several Judge Cards: what changing the judge did to its agreement with the
//! maintainers, over the same stored answers.

use serde_json::Value;

use super::card::JudgeResult;

/// The server's κ for a judge: the stored record's, else the measurement it answered.
fn kappa(j: &JudgeResult) -> Option<f64> {
    let stored = j
        .trust
        .as_ref()
        .ok()
        .and_then(|t| t.pointer("/calibration/kappa"));
    let measured = j
        .computed
        .as_ref()
        .ok()
        .and_then(|c| c.pointer("/metrics/kappa"));
    stored.or(measured).and_then(Value::as_f64)
}

/// "Same answers, same judge model: kappa A (first) -> B (second), delta +d; the judge flips on
/// x% / y% of items when re-run unchanged." κ is the server's; the flip rates are the recording's.
/// Stated, not tested: no significance is claimed because none is computed.
pub(crate) fn comparison(judges: &[JudgeResult]) -> Option<String> {
    let (first, rest) = judges.split_first()?;
    if rest.is_empty() {
        return None;
    }
    let same_model = rest.iter().all(|j| j.judge == first.judge);
    let name = |j: &JudgeResult| j.label.unwrap_or(j.judge).to_string();
    let k0 = kappa(first);
    let mut line = format!(
        "{}: kappa {} ({})",
        if same_model {
            "Same answers, same judge model"
        } else {
            "Same answers"
        },
        k0.map_or("undefined".into(), |k| format!("{k:.2}")),
        name(first)
    );
    for j in rest {
        match (k0, kappa(j)) {
            (Some(a), Some(b)) => {
                line.push_str(&format!(" -> {b:.2} ({}), delta {:+.2}", name(j), b - a))
            }
            (_, k) => line.push_str(&format!(
                " -> {} ({})",
                k.map_or("undefined".into(), |k| format!("{k:.2}")),
                name(j)
            )),
        }
    }
    if judges.iter().any(|j| j.repeatability.is_some()) {
        let rates: Vec<String> = judges
            .iter()
            .map(|j| {
                j.repeatability.map_or("not measured".into(), |r| {
                    format!("{:.0}%", r.flip_rate * 100.0)
                })
            })
            .collect();
        line.push_str(&format!(
            "; {} on {} of items when re-run unchanged",
            if same_model {
                "the judge flips"
            } else {
                "the judges flip"
            },
            rates.join(" / ")
        ));
    }
    line.push('.');
    Some(line)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::demo::pack_judges::Repeatability;
    use serde_json::json;

    fn result<'a>(label: &'a str, kappa: f64, rep: Option<&'a Repeatability>) -> JudgeResult<'a> {
        JudgeResult {
            judge: "anthropic/claude-fable-5-2",
            label: Some(label),
            rubric: "r",
            rubric_id: "rid".into(),
            computed: Ok(json!({"metrics": {"kappa": kappa}})),
            trust: Ok(json!({"calibration": {"kappa": kappa}})),
            repeatability: rep,
        }
    }

    fn rep(rate: f64) -> Repeatability {
        Repeatability {
            repeats: 3,
            items: 36,
            flipped: 2,
            flip_rate: rate,
        }
    }

    #[test]
    fn the_line_states_both_kappas_the_delta_and_the_recorded_flips() {
        let (a, b) = (rep(0.056), rep(0.04));
        let line = comparison(&[
            result("issue only", 0.5714, Some(&a)),
            result("with the SIG map", 0.7143, Some(&b)),
        ])
        .expect("two judges compare");
        assert_eq!(
            line,
            "Same answers, same judge model: kappa 0.57 (issue only) -> 0.71 (with the SIG map), \
             delta +0.14; the judge flips on 6% / 4% of items when re-run unchanged."
        );
        assert!(!line.contains("significant"));
    }

    #[test]
    fn one_judge_has_no_line_and_unmeasured_parts_say_so() {
        assert!(comparison(&[result("only", 0.6, None)]).is_none());
        let a = rep(0.1);
        let mut undefined = result("map", 0.0, None);
        undefined.trust = Ok(json!({"calibration": null}));
        undefined.computed = Ok(json!({"metrics": {"kappa": null}}));
        let line = comparison(&[result("issue", 0.6, Some(&a)), undefined]).expect("line");
        assert_eq!(
            line,
            "Same answers, same judge model: kappa 0.60 (issue) -> undefined (map); the judge \
             flips on 10% / not measured of items when re-run unchanged."
        );
        let line = comparison(&[result("a", 0.6, None), result("b", 0.5, None)]).expect("line");
        assert!(line.ends_with("delta -0.10."), "{line}");
    }
}
