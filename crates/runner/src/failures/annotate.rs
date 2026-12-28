//! Reading a tagging answer. Pure, and strict where leniency would invent a clean trace.

use std::collections::BTreeSet;

use lighttrack_core::ModeHit;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// One usable answer. `hits` empty and `none_fit` false is the model saying nothing went wrong.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct Tagged {
    pub(crate) hits: Vec<Hit>,
    pub(crate) none_fit: bool,
    /// Keys the answer named that the list does not have. Counted; never stored.
    pub(crate) unknown_keys: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Hit {
    pub(crate) key: String,
    pub(crate) score: f64,
    /// The `[step N]` cited, from 1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) step: Option<usize>,
}

/// Read an answer against the list's `keys`. An answer that contradicts itself is unusable, not
/// clean: "modes" with no mode in it says something was seen and does not say what.
pub(crate) fn parse(v: &Value, keys: &BTreeSet<&str>) -> Result<Tagged, String> {
    let outcome = v["outcome"].as_str().ok_or("no outcome")?;
    let rows = v["modes"].as_array().ok_or("no modes array")?;
    match outcome {
        "no_failure" | "none_fit" if !rows.is_empty() => {
            return Err(format!("outcome {outcome} with modes listed"));
        }
        "no_failure" => return Ok(Tagged::default()),
        "none_fit" => {
            return Ok(Tagged {
                none_fit: true,
                ..Tagged::default()
            })
        }
        "modes" => {}
        other => return Err(format!("unknown outcome '{other}'")),
    }
    let mut out = Tagged::default();
    for row in rows {
        let key = row["key"].as_str().ok_or("a mode without a key")?;
        let score = row["score"].as_f64().ok_or("a mode without a score")?;
        if !(0.0..=1.0).contains(&score) {
            return Err(format!("score {score} is outside 0..1"));
        }
        if !keys.contains(key) {
            out.unknown_keys += 1;
            continue;
        }
        // Zero is the model listing a mode to say it is absent.
        if score == 0.0 {
            continue;
        }
        let hit = Hit {
            key: key.to_string(),
            score,
            step: row["evidence_step"]
                .as_u64()
                .and_then(|n| usize::try_from(n).ok())
                .filter(|n| *n > 0),
        };
        match out.hits.iter_mut().find(|h| h.key == key) {
            Some(h) if h.score >= score => {}
            Some(h) => *h = hit,
            None => out.hits.push(hit),
        }
    }
    if out.hits.is_empty() {
        if out.unknown_keys == 0 {
            return Err("outcome modes with no mode listed".into());
        }
        // It saw a failure and named nothing on the list: a gap in the list, not a clean trace.
        out.none_fit = true;
    }
    Ok(out)
}

impl Tagged {
    /// The hits as stored. A step the trace does not have cites nothing.
    pub(crate) fn mode_hits(&self, step_spans: &[String]) -> Vec<ModeHit> {
        self.hits
            .iter()
            .map(|h| ModeHit {
                key: h.key.clone(),
                score: h.score,
                evidence_span_id: h.step.and_then(|n| step_spans.get(n - 1).cloned()),
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn read(v: Value) -> Result<Tagged, String> {
        parse(&v, &BTreeSet::from(["lost-order", "wrong-refund"]))
    }

    fn hit(key: &str, score: f64, step: i64) -> Value {
        json!({ "key": key, "score": score, "evidence_step": step })
    }

    #[test]
    fn unknown_keys_are_counted_and_never_kept() {
        let t = read(json!({ "outcome": "modes",
            "modes": [hit("lost-order", 0.9, 2), hit("made-up", 0.8, 1)] }))
        .expect("usable");
        assert_eq!((t.hits.len(), t.unknown_keys, t.none_fit), (1, 1, false));
        let t =
            read(json!({ "outcome": "modes", "modes": [hit("made-up", 0.8, 1)] })).expect("usable");
        assert!(t.hits.is_empty() && t.none_fit, "a failure was seen: {t:?}");
    }

    #[test]
    fn an_answer_that_contradicts_itself_is_unusable_not_clean() {
        for bad in [
            json!({ "outcome": "modes", "modes": [] }),
            json!({ "outcome": "modes", "modes": [hit("lost-order", 0.0, 1)] }),
            json!({ "outcome": "no_failure", "modes": [hit("lost-order", 0.9, 1)] }),
            json!({ "outcome": "modes", "modes": [hit("lost-order", 85.0, 1)] }),
            json!({ "outcome": "fine", "modes": [] }),
            json!({ "modes": [] }),
            json!({ "outcome": "no_failure" }),
        ] {
            assert!(read(bad.clone()).is_err(), "{bad}");
        }
        assert_eq!(
            read(json!({ "outcome": "no_failure", "modes": [] })),
            Ok(Tagged::default())
        );
    }

    #[test]
    fn evidence_is_a_span_the_trace_has_or_nothing() {
        let t = read(json!({ "outcome": "modes",
            "modes": [hit("lost-order", 0.4, 2), hit("lost-order", 0.9, 1), hit("wrong-refund", 1.0, 9)] }))
        .expect("usable");
        let hits = t.mode_hits(&["span-a".into(), "span-b".into()]);
        assert_eq!(hits.len(), 2, "one row per mode, the clearest one");
        assert_eq!(hits[0].evidence_span_id.as_deref(), Some("span-a"));
        assert_eq!(hits[1].evidence_span_id, None);
    }
}
