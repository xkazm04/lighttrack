//! `--from-trials`: trials somebody already ran, one JSON object per line. Reads a file and nothing
//! else: this module is handed no client and no engine, so it has nothing to call with.

use std::collections::HashMap;

use anyhow::{anyhow, bail, Context, Result};
use serde::Deserialize;
use serde_json::json;

use lighttrack_core::CaseTrials;

use super::Measured;

/// Unknown keys are refused because of the one that matters: a row that says `"pass": false` and
/// `"error": "timeout"` is a crash, and reading past the second key would count it as a failure.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Row {
    case: String,
    side: Side,
    pass: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Side {
    Target,
    Reference,
}

pub(super) fn read(path: &str, only: &[String]) -> Result<Measured> {
    let text = std::fs::read_to_string(path).with_context(|| format!("reading trials {path}"))?;
    Ok(Measured {
        trials: count(&text, only).with_context(|| format!("trials {path}"))?,
        source: json!({ "from_trials": path }),
        warnings: Vec::new(),
        run: None,
    })
}

/// The counts per case, in the order the file first names each case.
pub(super) fn count(text: &str, only: &[String]) -> Result<Vec<CaseTrials>> {
    let mut out: Vec<CaseTrials> = Vec::new();
    let mut at: HashMap<String, usize> = HashMap::new();
    for (i, line) in text.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let row: Row = serde_json::from_str(line).map_err(|e| {
            anyhow!(
                "line {}: {e}; a row is {{\"case\", \"side\": \"target\"|\"reference\", \"pass\": \
                 true|false}}, and a trial that crashed is left out, not written as a failure",
                i + 1
            )
        })?;
        if row.case.trim().is_empty() {
            bail!("line {}: `case` is empty", i + 1);
        }
        let k = *at.entry(row.case.clone()).or_insert_with(|| {
            out.push(CaseTrials {
                case: row.case,
                ..CaseTrials::default()
            });
            out.len() - 1
        });
        let t = &mut out[k];
        let (passes, trials) = match row.side {
            Side::Target => (&mut t.target_passes, &mut t.target_trials),
            Side::Reference => (&mut t.reference_passes, &mut t.reference_trials),
        };
        *passes += u32::from(row.pass);
        *trials += 1;
    }
    if out.is_empty() {
        bail!("the file holds no trials");
    }
    if let Some(missing) = only.iter().find(|c| !at.contains_key(*c)) {
        bail!("no trial names case '{missing}'");
    }
    out.retain(|t| only.is_empty() || only.contains(&t.case));
    Ok(out)
}
