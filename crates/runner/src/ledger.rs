//! The attempt ledger behind `lt-runner try`: one `lighttrack-attempt/1` line per target per try,
//! in `.lighttrack/attempts/<spec-name>.jsonl`, and the rule that decides when a try may claim it
//! improved anything.
//!
//! **Why a ledger.** An agent tuning descriptions runs the dev cases again and again. Each try is
//! another look at noise, so a per-try α of 0.05 claims a false improvement on ≈87% of 40-try
//! sessions with no true effect. The ledger counts tries within a *family* (the spec with the
//! catalog's text replaced by its tool names: editing descriptions stays one family, editing cases
//! or the rubric starts another) and spends the family-wise α across the budget: a try may claim
//! `improved` only when its paired test is significant at `ALPHA / attempts`, and only while
//! `k ≤ attempts`. Past the budget every claim is `refused`; the run is still recorded.
//!
//! **Which test.** The paired per-case deltas and their mean and 95% interval are the existing
//! paired verdict's (`paired_z`). The *claim* reads the same deltas with the stderr taken under the
//! null hypothesis (`Σd / √Σd²`): on 0/1 outcomes the plug-in stderr shrinks exactly when a try
//! looks best, and a simulated null run then claims `improved` on 10–16% of sessions for suites of
//! 20 cases or fewer. The null-variance form holds the family-wise rate under 5% at every size.
//!
//! Self-contained (core and serde only) so `tests/try_ledger.rs` can include it and run the null
//! simulation in-process.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use lighttrack_core::stats::normal::{bonferroni_alpha, two_sided_p};
use lighttrack_core::stats::{paired_z, Summary, ALPHA, Z_95};

pub(crate) const SCHEMA: &str = "lighttrack-attempt/1";
/// The other line this file holds (`crate::admission`): a regression case's proof, not a try.
pub(crate) const ADMISSION: &str = "lighttrack-admission/1";

/// One ledger line: one target's result on one try.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Attempt {
    pub(crate) schema: String,
    pub(crate) family: String,
    /// This target's try number within the family, from 1.
    pub(crate) ordinal: u32,
    pub(crate) budget: u32,
    /// The target label.
    pub(crate) variant: String,
    pub(crate) tier: String,
    pub(crate) n: usize,
    pub(crate) per_case: BTreeMap<String, u8>,
    pub(crate) pass_rate: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) delta: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) ci95: Option<[f64; 2]>,
    pub(crate) alpha_used: f64,
    /// `exploratory` | `improved` | `refused`.
    pub(crate) claim: String,
    /// How many times the ledger's family has changed, this line included.
    pub(crate) resets: u32,
    pub(crate) at: String,
}

/// The ledger of a spec: `.lighttrack/attempts/<spec-name>.jsonl` under the current directory.
pub(crate) fn default_path(spec_name: &str) -> PathBuf {
    let keep = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
    let safe: String = spec_name
        .chars()
        .map(|c| if keep(c) { c } else { '-' })
        .collect();
    Path::new(".lighttrack")
        .join("attempts")
        .join(format!("{safe}.jsonl"))
}

/// Every try in the ledger at `path`; a missing file is an empty ledger.
pub(crate) fn read(path: &Path) -> Result<Vec<Attempt>, String> {
    lines(path, SCHEMA)
}

/// The lines of `path` that carry `schema`. A line of the ledger's other kind is skipped; one of no
/// known kind is an error, because a skipped line is a try nobody counts.
pub(crate) fn lines<T: DeserializeOwned>(path: &Path, schema: &str) -> Result<Vec<T>, String> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(format!("reading {}: {e}", path.display())),
    };
    let mut out = Vec::new();
    for (i, l) in text
        .lines()
        .enumerate()
        .filter(|(_, l)| !l.trim().is_empty())
    {
        let at = |why: String| format!("{} line {}: {why}", path.display(), i + 1);
        let v: Value = serde_json::from_str(l).map_err(|e| at(e.to_string()))?;
        match v["schema"].as_str() {
            Some(s) if s == schema => {
                out.push(serde_json::from_value(v).map_err(|e| at(e.to_string()))?);
            }
            Some(SCHEMA | ADMISSION) => {}
            other => return Err(at(format!("unknown schema {other:?}"))),
        }
    }
    Ok(out)
}

/// Append lines, creating the directory and file as needed.
pub(crate) fn append<T: Serialize>(path: &Path, lines: &[T]) -> Result<(), String> {
    use std::io::Write;
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir).map_err(|e| format!("creating {}: {e}", dir.display()))?;
    }
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .map_err(|e| format!("opening {}: {e}", path.display()))?;
    for a in lines {
        let l = serde_json::to_string(a).map_err(|e| e.to_string())?;
        writeln!(f, "{l}").map_err(|e| format!("writing {}: {e}", path.display()))?;
    }
    Ok(())
}

/// The reset count a new line of `family` carries: the last line's count, plus one when the family
/// changed under it. The first line of a ledger starts at 0.
pub(crate) fn resets(history: &[Attempt], family: &str) -> u32 {
    match history.last() {
        None => 0,
        Some(last) if last.family == family => last.resets,
        Some(last) => last.resets + 1,
    }
}

/// The ordinal of `variant`'s next try in `family`, and its previous line there.
pub(crate) fn position<'a>(
    history: &'a [Attempt],
    family: &str,
    variant: &str,
) -> (u32, Option<&'a Attempt>) {
    let mine: Vec<&Attempt> = history
        .iter()
        .filter(|a| a.family == family && a.variant == variant)
        .collect();
    (mine.len() as u32 + 1, mine.last().copied())
}

/// What a try may say about itself.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Claim {
    /// `exploratory` | `improved` | `refused`.
    pub(crate) claim: &'static str,
    /// The per-target word: `first`, `improved`, `exploratory_gain`, `exploratory_loss`,
    /// `unchanged`, or `refused`.
    pub(crate) verdict: &'static str,
    pub(crate) delta: Option<f64>,
    pub(crate) ci95: Option<[f64; 2]>,
    pub(crate) alpha_used: f64,
}

fn r4(x: f64) -> f64 {
    (x * 10_000.0).round() / 10_000.0
}

/// Decide a try's claim from its per-case outcomes and the previous try's, paired by case id.
pub(crate) fn claim(
    prev: Option<&BTreeMap<String, u8>>,
    cur: &BTreeMap<String, u8>,
    ordinal: u32,
    budget: u32,
) -> Claim {
    let alpha_used = bonferroni_alpha(ALPHA, budget.max(1) as usize);
    let over = ordinal > budget;
    let Some(prev) = prev else {
        return Claim {
            claim: if over { "refused" } else { "exploratory" },
            verdict: if over { "refused" } else { "first" },
            delta: None,
            ci95: None,
            alpha_used,
        };
    };
    let deltas: Vec<f64> = cur
        .iter()
        .filter_map(|(id, c)| prev.get(id).map(|p| f64::from(*c) - f64::from(*p)))
        .collect();
    let (delta, ci95) = match paired_z(&deltas) {
        Some((mean, _, _)) => {
            let s = Summary::of(&deltas);
            // A per-case delta lives in [-1, 1]; so does any honest interval for its mean.
            let bound = |x: f64| r4(x.clamp(-1.0, 1.0));
            (
                Some(r4(mean)),
                Some([bound(mean - Z_95 * s.stderr), bound(mean + Z_95 * s.stderr)]),
            )
        }
        None => (None, None),
    };
    let sum: f64 = deltas.iter().sum();
    let sq: f64 = deltas.iter().map(|d| d * d).sum();
    let p_null = if sq > 0.0 {
        two_sided_p(sum / sq.sqrt())
    } else {
        1.0
    };
    let gain = sum > 0.0;
    let (claim, verdict) = if over {
        ("refused", "refused")
    } else if gain && p_null < alpha_used {
        ("improved", "improved")
    } else if sum > 0.0 {
        ("exploratory", "exploratory_gain")
    } else if sum < 0.0 {
        ("exploratory", "exploratory_loss")
    } else {
        ("exploratory", "unchanged")
    };
    Claim {
        claim,
        verdict,
        delta,
        ci95,
        alpha_used,
    }
}
