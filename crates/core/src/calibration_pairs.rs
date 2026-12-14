//! Pairing stored judge verdicts with stored human labels, for a server-side calibration (WP7).
//!
//! The client-computed κ a `POST /v1/calibrations` carries is a claim; this is the measurement the
//! server can make itself from rows it already holds. Pure — the API fetches the rows, this pairs
//! them, [`crate::calibration::agreement`] measures them.
//!
//! A pair is one subject that carries both a verdict by the judge and a human label. There are two
//! kinds of subject:
//!
//! - an **event** (a per-call verdict's event, or a trace verdict's root span), labelled as
//!   `event:<id>`. The newest verdict and the newest label per event win: a re-judged event is one
//!   subject, not two pairs.
//! - a **verdict itself**, labelled as `score:<id>`. This is how a benchmark cell is labelled: a
//!   compare cell is anchored to a run and a case, never to an event, so the only thing a person
//!   can point at is the stored verdict and the answer it carries. A verdict with its own label
//!   pairs with that label and takes no part in the per-event grouping.
//!
//! Everything that could not be paired is counted by reason, never folded in as a zero.

use std::collections::HashMap;

use serde::Serialize;

use crate::label::{Label, LabelSubject};
use crate::score::{Score, ScoreDim};

/// What is being measured.
#[derive(Debug, Clone, Default)]
pub struct PairSpec {
    /// `None` = the overall verdict (`value / max` vs `label.value`); `Some(key)` = that one rubric
    /// dimension on both sides (`detail.dimensions[key]` vs `label.dimensions[key]`).
    pub dimension: Option<String>,
    /// Only labels formed under this rubric, or under none (a general opinion calibrates any
    /// rubric). `None` = only rubric-less labels.
    pub rubric_id: Option<String>,
}

/// Why rows did not become pairs.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct PairSkips {
    /// Judge verdicts on a subject nobody labelled.
    pub unlabelled_verdicts: u32,
    /// Labels on a subject this judge never scored.
    pub unjudged_labels: u32,
    /// Older verdicts superseded by a newer one on the same subject.
    pub superseded_verdicts: u32,
    /// Verdicts that carry no breakdown for the requested dimension (a legacy row with no
    /// `detail`, or the dimension was voided).
    pub verdict_missing_dimension: u32,
    /// Labels that carry no score for the requested dimension.
    pub label_missing_dimension: u32,
    /// Verdicts with no event and no label of their own: nothing a label is about.
    pub unanchored_verdicts: u32,
}

/// Where a pair came from, for a caller that needs to group pairs (a κ interval resamples whole
/// cases, and a case is `run_id` + `case_index` resolved to its benchmark).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairAnchor {
    /// The paired verdict's id.
    pub score_id: String,
    /// The label that was paired with it.
    pub label_id: String,
    pub run_id: Option<String>,
    pub case_index: Option<u32>,
}

/// The paired `(human, judge)` values in 0..1, plus what was skipped and why.
#[derive(Debug, Clone, Default)]
pub struct Paired {
    pub pairs: Vec<(f64, f64)>,
    /// The subject of each pair, in `pairs` order: an event id, or `score:<id>` for a verdict
    /// that was labelled directly.
    pub subjects: Vec<String>,
    /// The verdict and label behind each pair, in `pairs` order.
    pub anchors: Vec<PairAnchor>,
    pub skips: PairSkips,
}

fn dim_value(dims: &[ScoreDim], key: &str) -> Option<f64> {
    dims.iter()
        .find(|d| d.key == key && !d.voided && d.value.is_finite())
        .map(|d| d.value.clamp(0.0, 1.0))
}

fn judge_value(s: &Score, dimension: Option<&str>) -> Option<f64> {
    match dimension {
        None => (s.max > 0.0).then(|| (s.value / s.max).clamp(0.0, 1.0)),
        Some(k) => dim_value(&s.detail.as_ref()?.dimensions, k),
    }
}

fn human_value(l: &Label, dimension: Option<&str>) -> Option<f64> {
    match dimension {
        None => Some(l.value.clamp(0.0, 1.0)),
        Some(k) => dim_value(&l.dimensions, k),
    }
}

/// One verdict against one label, pushed as a pair or counted as the skip it is.
fn push_pair(out: &mut Paired, subject: String, s: &Score, l: &Label, dim: Option<&str>) {
    let Some(j) = judge_value(s, dim) else {
        out.skips.verdict_missing_dimension += 1;
        return;
    };
    let Some(h) = human_value(l, dim) else {
        out.skips.label_missing_dimension += 1;
        return;
    };
    out.pairs.push((h, j));
    out.subjects.push(subject);
    out.anchors.push(PairAnchor {
        score_id: s.id.clone(),
        label_id: l.id.clone(),
        run_id: s.run_id.clone(),
        case_index: s.case_index,
    });
}

/// Pair `scores` (one judge's verdicts) with `labels` on the same subjects. Inputs may come in any
/// order; recency is decided on `created_at`.
pub fn pair(scores: &[Score], labels: &[Label], spec: &PairSpec) -> Paired {
    let dim = spec.dimension.as_deref();
    let mut out = Paired::default();

    // Newest label per event, and newest label per directly-labelled verdict.
    let mut newest_label: HashMap<&str, &Label> = HashMap::new();
    let mut score_label: HashMap<&str, &Label> = HashMap::new();
    for l in labels {
        let by_subject = match &l.subject {
            LabelSubject::Event(_) => &mut newest_label,
            LabelSubject::Score(_) => &mut score_label,
            LabelSubject::DatasetItem(_) => continue,
        };
        if l.rubric_id.is_some() && l.rubric_id != spec.rubric_id {
            continue;
        }
        let slot = by_subject.entry(l.subject.id()).or_insert(l);
        if l.created_at > slot.created_at {
            *slot = l;
        }
    }

    let mut newest_score: HashMap<&str, &Score> = HashMap::new();
    let mut labelled_directly: Vec<&Score> = Vec::new();
    for s in scores {
        // A verdict a person labelled by its own id pairs with that label, whatever else it is
        // anchored to: the label is about this verdict and no other.
        if score_label.contains_key(s.id.as_str()) {
            labelled_directly.push(s);
            continue;
        }
        let Some(ev) = s.event_id.as_deref() else {
            out.skips.unanchored_verdicts += 1;
            continue;
        };
        match newest_score.get_mut(ev) {
            Some(slot) => {
                out.skips.superseded_verdicts += 1;
                if s.created_at > slot.created_at {
                    *slot = s;
                }
            }
            None => {
                newest_score.insert(ev, s);
            }
        }
    }

    let mut subjects: Vec<&str> = newest_score.keys().copied().collect();
    subjects.sort_unstable();
    for ev in subjects {
        let s = newest_score[ev];
        let Some(l) = newest_label.get(ev) else {
            out.skips.unlabelled_verdicts += 1;
            continue;
        };
        push_pair(&mut out, ev.to_string(), s, l, dim);
    }
    labelled_directly.sort_unstable_by(|a, b| a.id.cmp(&b.id));
    for s in &labelled_directly {
        let l = score_label[s.id.as_str()];
        push_pair(&mut out, l.subject.to_query(), s, l, dim);
    }
    let judged: std::collections::HashSet<&str> =
        labelled_directly.iter().map(|s| s.id.as_str()).collect();
    out.skips.unjudged_labels = newest_label
        .keys()
        .filter(|ev| !newest_score.contains_key(*ev))
        .count() as u32
        + score_label
            .keys()
            .filter(|id| !judged.contains(*id))
            .count() as u32;
    out
}

#[cfg(test)]
#[path = "calibration_pairs_tests.rs"]
mod tests;
