//! `--cases`: a targeted re-run over chosen cases (track residue, M32).
//!
//! The request rides the same `report_extra` passthrough a spec's unresolved cases do, in two steps:
//! the caller puts what was *asked for* under [`REQUESTED_KEY`] (the CLI's selectors, or a queued
//! job's indexes); [`resolve`] turns that into what *ran* once the case list is known — the
//! `cases_run` stamp `lighttrack_core::targeted_run` defines — and drops the request, so the run
//! report carries the fact and not the wish. Every mode then reads one [`CaseSubset`] off the extra.
//!
//! A targeted run is partial by construction: `spec::holds_partial` reads the same stamp, so the
//! gate answers exit 4 exactly as it does for any other partial run.

use std::collections::BTreeSet;

use anyhow::{anyhow, bail, Result};
use lighttrack_core::{
    check_in_range, normalize_cases, targeted_stamp, BenchmarkCase, CASES_RUN_KEY,
};
use serde_json::{json, Value};

/// The extra key holding the request before the case list is known. Never reaches a run report.
pub(crate) const REQUESTED_KEY: &str = "cases_requested";

/// Parse `--cases 3,7,refund-edge`: a number is a 1-based index, anything else a case `id`.
pub(crate) fn parse_selectors(raw: &str) -> Result<Vec<Value>> {
    let out: Vec<Value> = raw
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.parse::<u32>().map_or_else(|_| json!(s), |n| json!(n)))
        .collect();
    if out.is_empty() {
        bail!("--cases needs at least one case: 1-based indexes or case ids, comma-separated");
    }
    Ok(out)
}

/// `extra` with the request added — the one shape both the CLI and a queued job hand the run.
pub(crate) fn with_request(extra: Option<Value>, selectors: Vec<Value>) -> Value {
    let mut m = match extra {
        Some(Value::Object(o)) => o,
        _ => serde_json::Map::new(),
    };
    m.insert(REQUESTED_KEY.into(), Value::Array(selectors));
    Value::Object(m)
}

/// Turn the request into the stamp, against the case list the run is about to use. `None` when
/// nothing was requested. An index past the end or an id no case carries fails the run before a
/// paid call: a re-run that quietly covers fewer cases than asked is the failure this exists to end.
pub(crate) fn resolve(extra: Option<&Value>, cases: &[BenchmarkCase]) -> Result<Option<Value>> {
    let Some(requested) = extra.and_then(|e| e.get(REQUESTED_KEY)) else {
        return Ok(None);
    };
    let selectors = requested
        .as_array()
        .ok_or_else(|| anyhow!("cases must be a list"))?;
    let mut idx: Vec<u32> = Vec::with_capacity(selectors.len());
    for s in selectors {
        match (s.as_u64(), s.as_str()) {
            (Some(n), _) => {
                idx.push(u32::try_from(n).map_err(|_| anyhow!("case {n} is out of range"))?)
            }
            (None, Some(id)) => idx.push(index_of(cases, id)?),
            _ => bail!("cases takes 1-based indexes or case ids, got {s}"),
        }
    }
    let idx = normalize_cases(&idx).map_err(|e| anyhow!(e))?;
    check_in_range(&idx, cases.len()).map_err(|e| anyhow!(e))?;
    let mut m = match extra {
        Some(Value::Object(o)) => o.clone(),
        _ => serde_json::Map::new(),
    };
    m.remove(REQUESTED_KEY);
    if let Value::Object(stamp) = targeted_stamp(&idx) {
        m.extend(stamp);
    }
    Ok(Some(Value::Object(m)))
}

fn index_of(cases: &[BenchmarkCase], id: &str) -> Result<u32> {
    let mut hits = cases
        .iter()
        .enumerate()
        .filter(|(_, c)| c.id.as_deref() == Some(id));
    match (hits.next(), hits.next()) {
        (Some((i, _)), None) => Ok(i as u32 + 1),
        (Some(_), Some(_)) => bail!("case id '{id}' names more than one case; use its index"),
        _ => bail!("no case has id '{id}' (cases may also be named by 1-based index)"),
    }
}

/// Which cases a run covers. Whole unless the extra carries the targeted stamp.
#[derive(Debug, Clone, Default)]
pub(crate) struct CaseSubset(Option<BTreeSet<u32>>);

impl CaseSubset {
    pub(crate) fn from_extra(extra: Option<&Value>) -> Self {
        let set = extra
            .and_then(|e| e.get(CASES_RUN_KEY))
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_u64().and_then(|n| u32::try_from(n).ok()))
                    .collect()
            });
        Self(set)
    }

    pub(crate) fn is_targeted(&self) -> bool {
        self.0.is_some()
    }

    /// Does the run cover this case (1-based)? A whole run covers every one.
    pub(crate) fn runs(&self, case: usize) -> bool {
        self.0
            .as_ref()
            .is_none_or(|s| u32::try_from(case).is_ok_and(|c| s.contains(&c)))
    }

    /// How many of `n_cases` the run covers.
    pub(crate) fn count(&self, n_cases: usize) -> usize {
        self.0.as_ref().map_or(n_cases, BTreeSet::len)
    }

    /// The line every mode prints, so a subset's figures are never read as the suite's.
    pub(crate) fn banner(&self, n_cases: usize) -> Option<String> {
        let s = self.0.as_ref()?;
        let list: Vec<String> = s.iter().map(u32::to_string).collect();
        Some(format!(
            "TARGETED RE-RUN: case(s) {} of {n_cases} — a subset. Every figure below, paired ones \
             included, covers only these cases; the run is recorded PARTIAL and is never a gate \
             verdict or a baseline.",
            list.join(", ")
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cases(ids: &[Option<&str>]) -> Vec<BenchmarkCase> {
        ids.iter()
            .map(|id| BenchmarkCase {
                input: "q".into(),
                id: id.map(str::to_string),
                holdout: false,
                ..Default::default()
            })
            .collect()
    }

    #[test]
    fn selectors_are_indexes_or_ids() {
        let s = parse_selectors(" 7, 3 ,refund-edge,").expect("parse");
        assert_eq!(s, vec![json!(7), json!(3), json!("refund-edge")]);
        assert!(parse_selectors(" , ").is_err());
    }

    /// The request becomes the stamp: sorted, deduplicated, ids resolved, and the request key gone
    /// so it cannot be stamped onto a run report beside the truth.
    #[test]
    fn a_request_resolves_to_the_stamp_and_keeps_the_other_extra() {
        let cs = cases(&[None, Some("a"), None, Some("b")]);
        let extra = with_request(
            Some(json!({ "prompt_name": "p" })),
            vec![json!(4), json!("a"), json!(4)],
        );
        let out = resolve(Some(&extra), &cs)
            .expect("resolve")
            .expect("targeted");
        assert_eq!(out[CASES_RUN_KEY], json!([2, 4]));
        assert_eq!(out["partial"], json!(true));
        assert_eq!(out["partial_reason"], json!("cases"));
        assert_eq!(out["prompt_name"], json!("p"));
        assert!(out.get(REQUESTED_KEY).is_none());
        assert!(crate::spec::holds_partial(Some(&out), "passed"));
        assert!(!crate::spec::holds_partial(Some(&out), "cancelled"));
        assert_eq!(resolve(Some(&json!({ "x": 1 })), &cs).expect("none"), None);
    }

    #[test]
    fn a_request_that_names_no_real_case_fails_before_the_run() {
        let cs = cases(&[Some("a"), Some("a"), None]);
        for (sel, needle) in [
            (json!(4), "3 case"),
            (json!(0), "1-based"),
            (json!("nope"), "no case has id"),
            (json!("a"), "more than one"),
            (json!(1.5), "indexes or case ids"),
        ] {
            let extra = with_request(None, vec![sel.clone()]);
            let e = resolve(Some(&extra), &cs)
                .expect_err("must refuse")
                .to_string();
            assert!(e.contains(needle), "{sel}: {e}");
        }
        let empty = with_request(None, vec![]);
        assert!(resolve(Some(&empty), &cs).is_err());
    }

    #[test]
    fn a_subset_covers_only_its_cases_and_a_whole_run_covers_all() {
        let whole = CaseSubset::from_extra(Some(&json!({ "partial": true })));
        assert!(!whole.is_targeted() && whole.runs(9) && whole.count(5) == 5);
        assert_eq!(whole.banner(5), None);
        let sub = CaseSubset::from_extra(Some(&targeted_stamp(&[3, 7])));
        assert!(sub.is_targeted() && sub.runs(3) && sub.runs(7) && !sub.runs(1));
        assert_eq!(sub.count(10), 2);
        let b = sub.banner(10).expect("banner");
        assert!(b.contains("3, 7 of 10") && b.contains("PARTIAL"), "{b}");
    }
}
