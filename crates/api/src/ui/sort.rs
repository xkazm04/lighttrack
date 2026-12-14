//! The matrix sort: which column, which way, and what "best" means per column. Lower wins for
//! latency, cost and the judge-vs-human gap; an absent value sorts last in either direction.

use super::model::{Agreement, Row};

#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) enum SortKey {
    Target,
    N,
    Mean,
    Pass,
    Dim(String),
    Acc(String),
    Agree,
    P50,
    Cost,
}

#[derive(Clone, Debug)]
pub(crate) struct Sort {
    pub(crate) key: SortKey,
    pub(crate) desc: bool,
}

impl Default for Sort {
    fn default() -> Self {
        Sort {
            key: SortKey::Mean,
            desc: true,
        }
    }
}

impl SortKey {
    pub(crate) fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "target" => SortKey::Target,
            "n" => SortKey::N,
            "mean" => SortKey::Mean,
            "pass" => SortKey::Pass,
            "agree" => SortKey::Agree,
            "p50" => SortKey::P50,
            "cost" => SortKey::Cost,
            _ => match s.split_once(':') {
                Some(("dim", k)) => SortKey::Dim(k.to_string()),
                Some(("acc", k)) => SortKey::Acc(k.to_string()),
                _ => return None,
            },
        })
    }
    pub(crate) fn as_param(&self) -> String {
        match self {
            SortKey::Target => "target".into(),
            SortKey::N => "n".into(),
            SortKey::Mean => "mean".into(),
            SortKey::Pass => "pass".into(),
            SortKey::Dim(k) => format!("dim:{k}"),
            SortKey::Acc(k) => format!("acc:{k}"),
            SortKey::Agree => "agree".into(),
            SortKey::P50 => "p50".into(),
            SortKey::Cost => "cost".into(),
        }
    }
    /// The direction a first click sorts in: best first. Lower is better for latency, cost and
    /// the judge-vs-human gap; names read A to Z.
    pub(crate) fn natural_desc(&self) -> bool {
        !matches!(
            self,
            SortKey::Target | SortKey::Agree | SortKey::P50 | SortKey::Cost
        )
    }
    /// The comparable value of a row in this column; `None` sorts last in either direction.
    pub(crate) fn value(&self, r: &Row) -> Option<f64> {
        match self {
            SortKey::Target => None,
            SortKey::N => Some(f64::from(r.run.n_cases)),
            SortKey::Mean => r.mean,
            SortKey::Pass => r.pass_rate,
            SortKey::Dim(k) => r.dims.get(k).copied(),
            SortKey::Acc(k) => r.accuracy.get(k).copied(),
            SortKey::Agree => r.agreement.as_ref().map(Agreement::gap),
            SortKey::P50 => r.run.p50_latency_ms.map(|v| v as f64),
            SortKey::Cost => r.cost_value(),
        }
    }
    /// The best value in this column, when there is a comparison to win (two or more values that
    /// differ).
    pub(crate) fn best(&self, rows: &[Row]) -> Option<f64> {
        let vals: Vec<f64> = rows.iter().filter_map(|r| self.value(r)).collect();
        if vals.len() < 2 || matches!(self, SortKey::Target | SortKey::N) {
            return None;
        }
        let (lo, hi) = vals
            .iter()
            .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), v| {
                (lo.min(*v), hi.max(*v))
            });
        // A column where everyone ties has no winner; marking them all would mark nothing.
        if hi - lo < 1e-9 {
            return None;
        }
        Some(if self.natural_desc() { hi } else { lo })
    }
}

pub(crate) fn sort_rows(rows: &mut [Row], s: &Sort) {
    rows.sort_by(|a, b| {
        if s.key == SortKey::Target {
            let o = a.target.cmp(&b.target);
            return if s.desc { o.reverse() } else { o };
        }
        match (s.key.value(a), s.key.value(b)) {
            (Some(x), Some(y)) => {
                let o = x.partial_cmp(&y).unwrap_or(std::cmp::Ordering::Equal);
                if s.desc {
                    o.reverse()
                } else {
                    o
                }
            }
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => a.target.cmp(&b.target),
        }
    });
}
