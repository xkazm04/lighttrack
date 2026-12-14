//! Per-case statistics: which cases of a benchmark still tell its targets apart (track residue, M32).
//!
//! A suite goes stale one case at a time. A case every target answers correctly in every run
//! measures nothing any more, and a case no target answers measures only that it is hard; both keep
//! costing a generation and a judge call per target per run. This module is the fold that says
//! which is which, from rows the runs already wrote.
//!
//! **Pure, and above the `Store` trait** (like the regression diff): the input is a flat list of
//! observed cells, so SQLite and Postgres cannot diverge on it and the Lab data can be folded in a
//! unit test with no server.
//!
//! Three classes and no fourth. The class is also the `tier` a mined case carries, and that key
//! has exactly these values; whether an agent may *see* a case is a different axis under a
//! different key, owned elsewhere.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

/// What a case still measures, over the runs that were folded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CaseClass {
    /// Some cell passed and some cell failed: the case tells targets (or runs) apart.
    Separating,
    /// No target passed it in any run.
    Hard,
    /// Every target passed it in every run.
    Saturated,
}

impl CaseClass {
    pub const ALL: [CaseClass; 3] = [CaseClass::Separating, CaseClass::Hard, CaseClass::Saturated];

    /// The stable wire string.
    pub fn as_str(self) -> &'static str {
        match self {
            CaseClass::Separating => "separating",
            CaseClass::Hard => "hard",
            CaseClass::Saturated => "saturated",
        }
    }
}

/// One observed cell: what one target did on one case in one run.
#[derive(Debug, Clone, PartialEq)]
pub struct CaseObservation {
    /// 1-based case index, the identity every run report already writes.
    pub case: u32,
    /// The case's stable id, when the benchmark carries one.
    pub case_id: Option<String>,
    pub target: String,
    pub pass: bool,
    /// The source of a label on the same subject that **contradicts** the verdict (`human`, or
    /// `outcome:<policy>@v<n>`), when there is one. A verdict nobody labelled is `None`, which is
    /// not agreement.
    pub judge_check: Option<String>,
}

/// One target's record on one case.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TargetCell {
    pub target: String,
    /// Cells observed (one per run that judged this case for this target).
    pub runs: u32,
    pub passes: u32,
}

/// One case, folded.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct CaseStat {
    pub case: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// `None` when a target in the fold never judged this case: with a cell missing, "every
    /// target passes" and "no target passes" are both unknown, and guessing either would retire
    /// or condemn a case on evidence nobody has.
    pub class: Option<CaseClass>,
    /// A label contradicts the verdict on at least one cell of this case. Such a case is kept
    /// whatever its class: the thing to fix is the judge, and the case is the evidence.
    pub judge_check: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub judge_check_sources: Vec<String>,
    /// One target both passed and failed this case across runs. A flag, not a class: the case
    /// separates runs of one configuration, which is noise to measure before reading a delta.
    #[serde(default)]
    pub unstable: bool,
    pub targets: Vec<TargetCell>,
    /// Targets in the fold with no cell on this case.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unmeasured: Vec<String>,
}

/// How many cases fell in each class.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ClassCounts {
    pub separating: u32,
    pub hard: u32,
    pub saturated: u32,
    pub unclassified: u32,
    pub judge_check: u32,
}

/// The fold's answer: every case, in case order, and the targets it ranged over.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct CaseStats {
    pub targets: Vec<String>,
    pub counts: ClassCounts,
    pub cases: Vec<CaseStat>,
}

/// One run the fold read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct CaseStatsRun {
    pub id: String,
    pub target: String,
    pub status: String,
}

/// `GET /v1/benchmarks/{id}/case-stats`: the fold plus which runs it was taken over.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct BenchmarkCaseStats {
    pub benchmark_id: String,
    /// The `runs=N` asked for: the newest N comparable runs **per target**.
    pub runs_requested: u32,
    pub runs: Vec<CaseStatsRun>,
    /// Runs left out, by reason (`unfinished`, `pairwise`, `instrument_moved`, `dataset_version`,
    /// `case_count`). A count, never silence: a fold over fewer runs than asked must say why.
    #[serde(default)]
    pub excluded: BTreeMap<String, u32>,
    /// Which labels could raise `judge_check`: `any`, `human`, or `outcome:<policy>[@v<n>]`.
    pub label_source: String,
    /// The project holds more labels than one request reads, so only the newest were consulted
    /// and a `judge_check` may be missing. Absent means every label was read.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub labels_truncated: bool,
    #[serde(flatten)]
    pub stats: CaseStats,
}

/// Fold observed cells into one [`CaseStat`] per case.
///
/// The target set is every target that appears anywhere in `observations`, so a target that
/// judged case 1 and not case 2 leaves case 2 unclassified rather than silently narrowing it.
pub fn fold(observations: &[CaseObservation]) -> CaseStats {
    let targets: BTreeSet<&str> = observations.iter().map(|o| o.target.as_str()).collect();
    // case -> target -> (cells, passes); BTreeMaps so the output order is the case order.
    let mut cells: BTreeMap<u32, BTreeMap<&str, (u32, u32)>> = BTreeMap::new();
    let mut ids: BTreeMap<u32, &str> = BTreeMap::new();
    let mut checks: BTreeMap<u32, BTreeSet<&str>> = BTreeMap::new();
    for o in observations {
        let cell = cells
            .entry(o.case)
            .or_default()
            .entry(o.target.as_str())
            .or_default();
        cell.0 += 1;
        cell.1 += u32::from(o.pass);
        if let Some(id) = o.case_id.as_deref() {
            ids.entry(o.case).or_insert(id);
        }
        if let Some(source) = o.judge_check.as_deref() {
            checks.entry(o.case).or_default().insert(source);
        }
    }

    let mut stats = CaseStats {
        targets: targets.iter().map(|t| t.to_string()).collect(),
        ..CaseStats::default()
    };
    for (case, by_target) in &cells {
        let unmeasured: Vec<String> = targets
            .iter()
            .filter(|t| !by_target.contains_key(*t))
            .map(|t| t.to_string())
            .collect();
        let (cells_n, passes_n) = by_target
            .values()
            .fold((0, 0), |(c, p), (cells, passes)| (c + cells, p + passes));
        let class = if !unmeasured.is_empty() {
            None
        } else if passes_n == 0 {
            Some(CaseClass::Hard)
        } else if passes_n == cells_n {
            Some(CaseClass::Saturated)
        } else {
            Some(CaseClass::Separating)
        };
        let sources: Vec<String> = checks
            .get(case)
            .map(|s| s.iter().map(|x| x.to_string()).collect())
            .unwrap_or_default();
        match class {
            Some(CaseClass::Separating) => stats.counts.separating += 1,
            Some(CaseClass::Hard) => stats.counts.hard += 1,
            Some(CaseClass::Saturated) => stats.counts.saturated += 1,
            None => stats.counts.unclassified += 1,
        }
        stats.counts.judge_check += u32::from(!sources.is_empty());
        stats.cases.push(CaseStat {
            case: *case,
            id: ids.get(case).map(|s| s.to_string()),
            class,
            judge_check: !sources.is_empty(),
            judge_check_sources: sources,
            unstable: by_target.values().any(|(c, p)| *p > 0 && p < c),
            targets: by_target
                .iter()
                .map(|(t, (runs, passes))| TargetCell {
                    target: t.to_string(),
                    runs: *runs,
                    passes: *passes,
                })
                .collect(),
            unmeasured,
        });
    }
    stats
}

/// What a proposal does with one folded case, and why.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Disposition {
    /// Saturated and unchallenged: it costs a call per target per run and separates nothing.
    Retire,
    /// Saturated, but a label contradicts the judge on it. Removing it would remove the evidence.
    KeepJudgeCheck,
    /// Still measuring something, or not measured well enough to say.
    Keep,
}

impl CaseStat {
    /// The retire rule, in one place: `saturated` retires unless `judge_check` holds it.
    pub fn disposition(&self) -> Disposition {
        match (self.class, self.judge_check) {
            (Some(CaseClass::Saturated), false) => Disposition::Retire,
            (Some(CaseClass::Saturated), true) => Disposition::KeepJudgeCheck,
            _ => Disposition::Keep,
        }
    }
}

#[cfg(test)]
mod lab_tests;

#[cfg(test)]
mod tests;
