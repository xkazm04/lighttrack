//! Per-target aggregates over the seeded cells: what the matrix prints and what each recorded
//! benchmark run carries.

use super::derive::Cell;
use super::pack::Target;

pub(crate) struct TargetAgg {
    pub(crate) target: String,
    pub(crate) n: usize,
    pub(crate) mean_overall: f64,
    pub(crate) pass_rate: f64,
    pub(crate) kind_acc: f64,
    /// The judge's mean on `triage_correct`, over the cells whose verdict carries that dimension.
    pub(crate) triage_judge: Option<f64>,
    /// The maintainers' mean on the same question (the human labels).
    pub(crate) triage_maint: f64,
    pub(crate) p50_ms: Option<u64>,
    pub(crate) p95_ms: Option<u64>,
    /// Sum over the priced cells; `None` when no cell carried a cost (unpriced, never `$0`).
    pub(crate) cost_usd: Option<f64>,
    pub(crate) unpriced: usize,
    pub(crate) tokens: u64,
}

pub(crate) const TRIAGE_DIM: &str = "triage_correct";

/// One aggregate per recorded target that has at least one seeded cell, in recording order.
pub(crate) fn aggregate(targets: &[Target], cells: &[Cell]) -> Vec<TargetAgg> {
    targets
        .iter()
        .filter_map(|t| {
            let mine: Vec<&Cell> = cells.iter().filter(|c| c.row.target == t.id).collect();
            (!mine.is_empty()).then(|| one(&t.id, &mine))
        })
        .collect()
}

fn one(target: &str, cells: &[&Cell]) -> TargetAgg {
    let n = cells.len();
    let frac = |k: usize| k as f64 / n as f64;
    let mean = |xs: &[f64]| (!xs.is_empty()).then(|| xs.iter().sum::<f64>() / xs.len() as f64);
    let triage: Vec<f64> = cells
        .iter()
        .filter_map(|c| c.row.verdict.dimension(TRIAGE_DIM))
        .collect();
    let mut lat: Vec<u64> = cells.iter().filter_map(|c| c.row.latency_ms).collect();
    lat.sort_unstable();
    let costs: Vec<f64> = cells.iter().filter_map(|c| c.row.cost_usd).collect();
    let overall: Vec<f64> = cells.iter().map(|c| c.row.verdict.overall).collect();
    let labels: Vec<f64> = cells.iter().map(|c| c.label).collect();
    TargetAgg {
        target: target.to_string(),
        n,
        mean_overall: mean(&overall).unwrap_or(0.0),
        pass_rate: frac(cells.iter().filter(|c| c.row.verdict.pass).count()),
        kind_acc: frac(cells.iter().filter(|c| c.kind_ok).count()),
        triage_judge: mean(&triage),
        triage_maint: mean(&labels).unwrap_or(0.0),
        p50_ms: percentile(&lat, 50),
        p95_ms: percentile(&lat, 95),
        cost_usd: (!costs.is_empty()).then(|| costs.iter().sum()),
        unpriced: n - costs.len(),
        tokens: cells.iter().map(|c| tokens(c.row.usage.as_ref())).sum(),
    }
}

/// Nearest-rank percentile of an ascending slice: the smallest value with at least `p`% of the
/// sample at or below it. A recorded latency, never an interpolated one.
pub(crate) fn percentile(sorted: &[u64], p: usize) -> Option<u64> {
    if sorted.is_empty() {
        return None;
    }
    let rank = (p * sorted.len()).div_ceil(100).max(1);
    sorted.get(rank - 1).copied()
}

fn tokens(usage: Option<&serde_json::Value>) -> u64 {
    let get = |k: &str| {
        usage
            .and_then(|u| u.get(k))
            .and_then(|v| v.as_u64())
            .unwrap_or(0)
    };
    get("input") + get("output")
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;
    use crate::demo::derive::cells;
    use crate::demo::fixture;
    use crate::demo::github::IssueText;

    #[test]
    fn percentile_is_nearest_rank() {
        assert_eq!(percentile(&[], 50), None);
        assert_eq!(percentile(&[7], 50), Some(7));
        assert_eq!(percentile(&[1, 2, 3], 50), Some(2));
        assert_eq!(percentile(&[1, 2, 3, 4], 50), Some(2));
        assert_eq!(percentile(&[1, 2, 3, 4], 95), Some(4));
    }

    #[test]
    fn aggregates_over_the_fixture() {
        let pack = fixture::pack();
        let texts: HashMap<String, IssueText> = pack
            .case
            .items
            .iter()
            .map(|i| {
                let t = IssueText {
                    title: "t".into(),
                    body: "b".into(),
                };
                (i.id.clone(), t)
            })
            .collect();
        let cs = cells(&pack, &texts);
        let aggs = aggregate(&pack.recording.targets, &cs);
        assert_eq!(aggs.len(), 2);
        let (opus, codex) = (&aggs[0], &aggs[1]);
        assert_eq!(opus.target, "claude/opus@low");
        assert_eq!(opus.n, 3);
        assert!((opus.pass_rate - 2.0 / 3.0).abs() < 1e-9);
        assert!((opus.kind_acc - 2.0 / 3.0).abs() < 1e-9);
        assert!((opus.triage_maint - 2.0 / 3.0).abs() < 1e-9);
        assert!((opus.mean_overall - 2.2 / 3.0).abs() < 1e-9);
        assert_eq!(opus.p50_ms, Some(2100));
        assert!((opus.cost_usd.expect("priced") - 0.009).abs() < 1e-9);
        assert_eq!(opus.unpriced, 0);
        assert_eq!(opus.tokens, 812 + 64 + 900 + 60 + 700 + 70);
        // The codex target carries no cost at all: unpriced, never $0.
        assert_eq!(codex.cost_usd, None);
        assert_eq!(codex.unpriced, 3);
        assert_eq!(codex.triage_judge, Some(1.0));
        assert!((codex.triage_maint - 2.0 / 3.0).abs() < 1e-9);
        assert_eq!(codex.p50_ms, Some(4100));
    }
}
