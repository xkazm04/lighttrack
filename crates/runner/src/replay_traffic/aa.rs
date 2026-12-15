//! The A/A replay: the served configuration asked its own traffic again.
//!
//! Before a delta between two configurations means anything, one has to know how much a
//! configuration disagrees with *itself* on this traffic — sampling, a provider's drift, a judge's
//! mood. `--aa` measures that: the candidate is the configuration that served the window, and the
//! share of requests whose pass/fail verdict flipped is recorded as the floor. Every later replay
//! of the same name and served target prints it beside its own delta; when no A/A was ever run the
//! field is `null` and the report says "not measured" — never a zero nobody measured.

use std::collections::BTreeMap;

use anyhow::{bail, Result};
use serde::Deserialize;
use serde_json::Value;

use lighttrack_core::AaFloor;

use super::candidate_arm::Candidate;
use super::score::Scorer;
use super::select::Replayable;
use super::served_arm;
use crate::cli::Cli;
use crate::dataset_import::enc;
use crate::http::get;

/// Replays read back when looking for the newest A/A of this traffic.
const LOOKBACK: usize = 500;

/// The one `provider/model` that served the cohort — the candidate of an A/A replay that named
/// none. Several is a refusal: "the served configuration" has to be one configuration.
pub(crate) fn served_spec(sampled: &[Replayable]) -> Result<String> {
    let targets = served_arm::targets(sampled);
    let mut names = targets.keys();
    match (names.next(), names.next()) {
        (Some(one), None) => Ok(one.clone()),
        _ => bail!(
            "--aa replays the served configuration against itself, and this window was served by \
             several ({}): narrow it with --served <provider/model>",
            targets.keys().cloned().collect::<Vec<_>>().join(", ")
        ),
    }
}

/// An A/A candidate named explicitly (to state the effort the traffic was served with, which an
/// event does not record) must still be the model that served it. An http candidate is taken on
/// the operator's word: an endpoint has no `provider/model` to compare.
pub(crate) fn check(candidate: &Candidate, sampled: &[Replayable]) -> Result<()> {
    let t = candidate.target();
    if !t.kind.is_model() {
        return Ok(());
    }
    let served = served_spec(sampled)?;
    let named = format!("{}/{}", t.provider, t.bare_model());
    if named != served {
        bail!(
            "--aa: the candidate '{}' is not the configuration that served this window ({served}); \
             drop --aa to compare two configurations",
            candidate.label()
        );
    }
    Ok(())
}

#[derive(Deserialize)]
struct Listed {
    #[serde(default)]
    replays: Vec<Value>,
}

/// The newest floor among `rows` (newest first) measured on the same served targets under the
/// same scorer. A floor measured by another scorer is a different quantity and is not borrowed.
fn newest_floor(rows: &[Value], served: &BTreeMap<String, u32>, scorer: Scorer) -> Option<AaFloor> {
    rows.iter().find_map(|r| {
        let same_targets = r["served_targets"]
            .as_object()
            .is_some_and(|t| t.len() == served.len() && t.keys().all(|k| served.contains_key(k)));
        if r["aa"].as_bool() != Some(true)
            || r["scored_by"].as_str() != Some(scorer.as_str())
            || !same_targets
        {
            return None;
        }
        serde_json::from_value::<AaFloor>(r["aa_floor"].clone()).ok()
    })
}

/// The self-disagreement floor an earlier A/A replay of this name measured, if any. Best-effort:
/// an unreadable list is "not measured", which is what the report will say.
pub(crate) fn floor(
    cli: &Cli,
    http: &reqwest::blocking::Client,
    project: &str,
    name: &str,
    sampled: &[Replayable],
    scorer: Scorer,
) -> Option<AaFloor> {
    let path = format!(
        "/v1/replays?project={}&name={}&limit={LOOKBACK}",
        enc(project),
        enc(name)
    );
    match get::<Listed>(cli, http, &path) {
        Ok(l) => newest_floor(&l.replays, &served_arm::targets(sampled), scorer),
        Err(e) => {
            eprintln!("  note: earlier A/A replays could not be read ({e:#})");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lighttrack_core::time::Timestamp;
    use serde_json::json;

    fn ev(target: &str) -> Replayable {
        Replayable {
            event_id: "e".into(),
            trace_id: None,
            ts: Timestamp::now(),
            system: None,
            user: "q".into(),
            served_output: "a".into(),
            served_target: target.into(),
            scrubbed: false,
        }
    }

    #[test]
    fn the_served_configuration_is_one_configuration() {
        assert_eq!(
            served_spec(&[ev("claude/opus"), ev("claude/opus")]).unwrap(),
            "claude/opus"
        );
        let err = served_spec(&[ev("claude/opus"), ev("openai/gpt")])
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("claude/opus, openai/gpt") && err.contains("--served"),
            "{err}"
        );
    }

    #[test]
    fn a_named_aa_candidate_must_be_the_model_that_served() {
        let sampled = [ev("claude/opus")];
        let same = Candidate::parse("claude/opus@low", None).unwrap();
        assert!(check(&same, &sampled).is_ok());
        let other = Candidate::parse("claude/sonnet@low", None).unwrap();
        let err = check(&other, &sampled).unwrap_err().to_string();
        assert!(
            err.contains("is not the configuration that served"),
            "{err}"
        );
        // An endpoint is taken on the operator's word.
        let http = Candidate::parse("http://127.0.0.1:9/t", None).unwrap();
        assert!(check(&http, &sampled).is_ok());
    }

    #[test]
    fn the_floor_is_the_newest_aa_of_the_same_targets_and_scorer() {
        let row = |id: &str, aa: bool, by: &str, target: &str| {
            json!({
                "id": id, "aa": aa, "scored_by": by, "served_targets": { target: 3 },
                "aa_floor": if aa { json!({ "run_id": id, "disagreement": 0.1, "n": 30 }) }
                            else { Value::Null },
            })
        };
        let rows = vec![
            row("plain", false, "outcome_reference", "claude/opus"),
            row("other-scorer", true, "judge", "claude/opus"),
            row("other-target", true, "outcome_reference", "claude/haiku"),
            row("newest", true, "outcome_reference", "claude/opus"),
            row("older", true, "outcome_reference", "claude/opus"),
        ];
        let served = BTreeMap::from([("claude/opus".to_string(), 36)]);
        let f = newest_floor(&rows, &served, Scorer::OutcomeReference).expect("a floor");
        assert_eq!((f.run_id.as_str(), f.n), ("newest", 30));
        assert_eq!(
            newest_floor(&rows, &served, Scorer::Judge).map(|f| f.run_id),
            Some("other-scorer".to_string())
        );
        // Nobody measured: nothing, which the report prints as "not measured".
        assert!(newest_floor(&rows[..1], &served, Scorer::OutcomeReference).is_none());
    }
}
