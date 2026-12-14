//! The proposal file: `lighttrack-spec-proposal/1`.
//!
//! A case is named by its 1-based position in the benchmark's case list as the folded runs saw it,
//! plus its `id` when the case carries one. Position is only an identity while the list does not
//! move, which is why the file records the runs it was folded from: a proposal is about those runs'
//! case list, and applying it to a later one is a decision for whoever reviews it.

use std::collections::BTreeMap;
use std::path::Path;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use lighttrack_core::{BenchmarkCaseStats, CaseClass, CaseStatsRun, ClassCounts, TargetCell};

use super::add::{AddEntry, Evidence};
use super::discriminate;

pub(crate) const SCHEMA: &str = "lighttrack-spec-proposal/1";

/// Why a saturated case is kept: a label contradicts the judge on it.
pub(crate) const KEEP_JUDGE_CHECK: &str = "judge_check";
pub(crate) const RETIRE_SATURATED: &str = "saturated";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Proposal {
    pub(crate) schema: String,
    pub(crate) benchmark: BenchmarkRef,
    pub(crate) generated_at: String,
    /// The runs the statistics were folded from, newest first per target.
    pub(crate) runs: Vec<CaseStatsRun>,
    pub(crate) stats: StatsSummary,
    /// Cases to add, one per distinct input: ids and hashes, never text. Empty when the proposal
    /// was mined from case statistics only.
    pub(crate) add: Vec<AddEntry>,
    pub(crate) retire: Vec<RetireEntry>,
    pub(crate) keep: Vec<KeepEntry>,
    /// What `add` was mined from and what was left out. Absent on a statistics-only proposal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) evidence: Option<Evidence>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct BenchmarkRef {
    pub(crate) id: String,
    pub(crate) name: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct StatsSummary {
    pub(crate) runs_requested: u32,
    pub(crate) label_source: String,
    /// Not every label was read, so a retired case may have a label against the judge that this
    /// proposal did not see.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) labels_truncated: bool,
    pub(crate) targets: Vec<String>,
    pub(crate) cases: u32,
    pub(crate) counts: ClassCounts,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) excluded: BTreeMap<String, u32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct RetireEntry {
    pub(crate) case: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) id: Option<String>,
    pub(crate) class: CaseClass,
    pub(crate) reason: String,
    /// Passes over judged cells per target: the whole of the evidence for retiring it.
    pub(crate) evidence: Vec<TargetCell>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct KeepEntry {
    pub(crate) case: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) id: Option<String>,
    pub(crate) class: CaseClass,
    pub(crate) reason: String,
    /// The label sources that contradicted the judge, e.g. `human`, `outcome:<policy>@v<n>`.
    pub(crate) sources: Vec<String>,
    pub(crate) detail: String,
}

pub(crate) fn build(name: &str, stats: &BenchmarkCaseStats, generated_at: &str) -> Proposal {
    let sorted = discriminate::sort(stats);
    let retire = sorted
        .retire
        .iter()
        .map(|c| RetireEntry {
            case: c.case,
            id: c.id.clone(),
            class: CaseClass::Saturated,
            reason: RETIRE_SATURATED.into(),
            evidence: c.targets.clone(),
        })
        .collect();
    let keep = sorted
        .keep_judge_check
        .iter()
        .map(|c| KeepEntry {
            case: c.case,
            id: c.id.clone(),
            class: CaseClass::Saturated,
            reason: KEEP_JUDGE_CHECK.into(),
            sources: c.judge_check_sources.clone(),
            detail: "every target passed it, but a label contradicts the judge on it: it is \
                     evidence about the judge, and retiring it would remove that evidence"
                .into(),
        })
        .collect();
    Proposal {
        schema: SCHEMA.into(),
        benchmark: BenchmarkRef {
            id: stats.benchmark_id.clone(),
            name: name.to_string(),
        },
        generated_at: generated_at.to_string(),
        runs: stats.runs.clone(),
        stats: StatsSummary {
            runs_requested: stats.runs_requested,
            label_source: stats.label_source.clone(),
            labels_truncated: stats.labels_truncated,
            targets: stats.stats.targets.clone(),
            cases: u32::try_from(stats.stats.cases.len()).unwrap_or(u32::MAX),
            counts: stats.stats.counts.clone(),
            excluded: stats.excluded.clone(),
        },
        add: Vec::new(),
        retire,
        keep,
        evidence: None,
    }
}

/// `evals/<name>.proposal.json`, with the name reduced to what is safe in a file name.
pub(crate) fn default_path(name: &str) -> String {
    let mut stem: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                '-'
            }
        })
        .collect();
    let trimmed = stem.trim_matches(|c| c == '-' || c == '.').to_string();
    stem = if trimmed.is_empty() {
        "benchmark".into()
    } else {
        trimmed
    };
    format!("evals/{stem}.proposal.json")
}

pub(crate) fn write(path: &str, proposal: &Proposal) -> Result<()> {
    if let Some(dir) = Path::new(path)
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
    {
        std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    }
    std::fs::write(path, serde_json::to_string_pretty(proposal)? + "\n")
        .with_context(|| format!("writing proposal {path}"))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use lighttrack_core::case_stats::{fold, CaseObservation};

    fn obs(case: u32, target: &str, pass: bool, check: Option<&str>) -> CaseObservation {
        CaseObservation {
            case,
            case_id: None,
            target: target.into(),
            pass,
            judge_check: check.map(str::to_string),
        }
    }

    /// Six cases over two targets: 1 separating, 2 hard, 3 and 4 saturated, 5 saturated with an
    /// outcome label against the judge, 6 judged by one target only.
    pub(crate) fn seeded() -> BenchmarkCaseStats {
        let source = Some("outcome:github-labels@v1");
        let stats = fold(&[
            obs(1, "a", true, None),
            obs(1, "b", false, None),
            obs(2, "a", false, None),
            obs(2, "b", false, None),
            obs(3, "a", true, None),
            obs(3, "b", true, None),
            obs(4, "a", true, None),
            obs(4, "b", true, None),
            obs(5, "a", true, source),
            obs(5, "b", true, None),
            obs(6, "a", true, None),
        ]);
        BenchmarkCaseStats {
            benchmark_id: "bench-1".into(),
            runs_requested: 5,
            runs: vec![
                CaseStatsRun {
                    id: "run-a".into(),
                    target: "a".into(),
                    status: "passed".into(),
                },
                CaseStatsRun {
                    id: "run-b".into(),
                    target: "b".into(),
                    status: "passed".into(),
                },
            ],
            excluded: BTreeMap::from([("instrument_moved".to_string(), 1)]),
            label_source: "any".into(),
            labels_truncated: false,
            stats,
        }
    }

    #[test]
    fn spec_propose_writes_a_file_whose_retire_and_keep_match_the_seeded_stats() {
        let stats = seeded();
        let dir = std::env::temp_dir().join(format!("lt-proposal-{}", lighttrack_core::new_id()));
        let path = dir.join("nested").join("triage.proposal.json");
        let path = path.to_string_lossy().to_string();
        let built = build("triage", &stats, "2026-12-14T00:00:00.000000000Z");
        write(&path, &built).expect("write");

        let text = std::fs::read_to_string(&path).expect("read back");
        let raw: serde_json::Value = serde_json::from_str(&text).expect("json");
        assert_eq!(raw["schema"], "lighttrack-spec-proposal/1");
        for key in [
            "benchmark",
            "generated_at",
            "runs",
            "stats",
            "add",
            "retire",
            "keep",
        ] {
            assert!(raw.get(key).is_some(), "missing {key}");
        }
        assert_eq!(raw["add"], serde_json::json!([]));

        let read: Proposal = serde_json::from_str(&text).expect("typed");
        assert_eq!(read, built);
        let retired: Vec<u32> = read.retire.iter().map(|r| r.case).collect();
        assert_eq!(retired, vec![3, 4]);
        assert!(read.retire.iter().all(|r| r.reason == "saturated"
            && r.class == CaseClass::Saturated
            && r.evidence.iter().all(|t| t.passes == t.runs)));
        assert_eq!(read.keep.len(), 1);
        assert_eq!(read.keep[0].case, 5);
        assert_eq!(read.keep[0].reason, "judge_check");
        assert_eq!(read.keep[0].sources, vec!["outcome:github-labels@v1"]);
        // The unclassified, hard and separating cases are in neither list.
        assert_eq!(read.stats.cases, 6);
        assert_eq!(read.stats.counts.unclassified, 1);
        assert_eq!(read.stats.excluded["instrument_moved"], 1);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn the_default_path_is_named_after_the_benchmark_and_safe_as_a_file_name() {
        assert_eq!(
            default_path("issue-triage"),
            "evals/issue-triage.proposal.json"
        );
        assert_eq!(default_path("a/b: c"), "evals/a-b--c.proposal.json");
        assert_eq!(default_path("../.."), "evals/benchmark.proposal.json");
        assert_eq!(default_path(""), "evals/benchmark.proposal.json");
    }
}
