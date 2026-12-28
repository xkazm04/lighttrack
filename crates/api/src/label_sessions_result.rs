//! What a label session has measured so far, and the calibration it may write.
//!
//! The session's κ is **reweighted to the population**: the queue takes half its cells from each
//! side of the judge, so the raw sample's table describes no run that happened. Each answered cell
//! counts for its stratum's population over its stratum's answered count, and the interval
//! resamples whole cases under the same weights ([`lighttrack_core::kappa_interval`]).

use std::collections::HashMap;

use lighttrack_core::time::Timestamp;

use lighttrack_core::calibration_record::KAPPA_BAR_FLOOR;
use lighttrack_core::kappa_interval::{bootstrap_interval, table, Table};
use lighttrack_core::label_queue::{best_case_kappa, futile};
use lighttrack_core::{
    agreement, new_id, CalibrationEvidence, CalibrationProvenance, CalibrationRecord, IntervalPair,
    JudgeTrustVerdict, Label, LabelFilter, LabelSession, LabelSessionResult, LabelSubject,
    NextStep, Score, SessionStatus, TrustInterval,
};

use crate::error::ApiError;
use crate::label_sessions_queue::{judge_pass, judge_value};
use crate::state::{spawn_db, AppState};

/// Why a session's result carries no calibration.
pub(crate) const UNANSWERED: &str = "unanswered";
pub(crate) const UNMEASURABLE: &str = "unmeasurable";

/// The bar a session is read against: the floor every server-side calibration defaults to.
pub(crate) const BAR: f64 = KAPPA_BAR_FLOOR;

/// A session's answers joined to its queue.
pub(crate) struct Progress {
    /// The verdict of each queue item still stored, by id.
    pub(crate) scores: HashMap<String, Score>,
    /// The session's newest answer per verdict id.
    pub(crate) labels: HashMap<String, Label>,
    /// Answered cells, in queue order.
    pub(crate) pairs: Vec<IntervalPair>,
    /// `(human, judge)` values of the answered cells, for the secondary metrics.
    values: Vec<(f64, f64)>,
    /// Queue index and judge side of each unanswered cell, in queue order.
    pub(crate) open: Vec<(usize, bool)>,
}

impl Progress {
    pub(crate) fn answered(&self) -> u32 {
        self.pairs.len() as u32
    }
    pub(crate) fn remaining(&self) -> u32 {
        self.open.len() as u32
    }
    /// Whether agreement on everything still unanswered could no longer clear the bar.
    pub(crate) fn futile(&self, s: &LabelSession) -> bool {
        let rest: Vec<bool> = self.open.iter().map(|(_, pass)| *pass).collect();
        futile(&self.pairs, &rest, &s.strata, BAR)
    }
    fn table(&self, s: &LabelSession) -> Option<Table> {
        table(&self.pairs, Some(&s.strata))
    }
}

/// The human's call on a cell: the explicit pass flag, else the value (the dimension's own when
/// the session measures one) at the session's line.
fn human(l: &Label, s: &LabelSession) -> (f64, bool) {
    let value = s
        .dimension
        .as_deref()
        .and_then(|k| l.dimensions.iter().find(|d| d.key == k))
        .map_or(l.value, |d| d.value)
        .clamp(0.0, 1.0);
    (value, l.pass.unwrap_or(value >= s.threshold))
}

pub(crate) async fn progress(st: &AppState, s: &LabelSession) -> Result<Progress, ApiError> {
    let (store, pid, sid) = (st.store.clone(), s.project_id.clone(), s.id.clone());
    let ids: Vec<String> = s.queue.iter().map(|q| q.score_id.clone()).collect();
    let (scores, labels) = spawn_db(move || {
        let mut scores = HashMap::new();
        for id in ids {
            if let Some(score) = store.get_score(Some(pid.as_str()).into(), &id)? {
                scores.insert(id, score);
            }
        }
        let labels = store.list_labels(&LabelFilter {
            project: Some(pid.clone()),
            session_id: Some(sid),
            limit: LabelFilter::MAX_LIMIT,
            ..Default::default()
        })?;
        // The sprint's κ is a human measurement: partition before pairing, as every label
        // statistic does (an outcome-derived label never carries a session, so this is a guard).
        let labels: Vec<Label> = labels
            .into_iter()
            .filter(|l| lighttrack_core::LabelSource::Human.admits(&l.labeler))
            .collect();
        Ok((scores, labels))
    })
    .await?;
    let mut newest: HashMap<String, Label> = HashMap::new();
    for l in labels {
        let LabelSubject::Score(id) = &l.subject else {
            continue;
        };
        match newest.get(id) {
            Some(prev) if prev.created_at >= l.created_at => {}
            _ => {
                newest.insert(id.clone(), l);
            }
        }
    }
    let mut out = Progress {
        scores,
        labels: newest,
        pairs: Vec::new(),
        values: Vec::new(),
        open: Vec::new(),
    };
    let dim = s.dimension.as_deref();
    for (i, q) in s.queue.iter().enumerate() {
        // A verdict deleted since the queue was pinned can be neither asked nor counted.
        let Some(score) = out.scores.get(&q.score_id) else {
            continue;
        };
        let Some(pass) = judge_pass(score, dim, s.threshold) else {
            continue;
        };
        match out.labels.get(&q.score_id) {
            Some(l) => {
                let (value, human_pass) = human(l, s);
                out.values
                    .push((value, judge_value(score, dim).unwrap_or(0.0)));
                out.pairs.push(IntervalPair {
                    subject: l.subject.to_query(),
                    cluster: q.case_key.clone(),
                    human_pass,
                    judge_pass: pass,
                });
            }
            None => out.open.push((i, pass)),
        }
    }
    Ok(out)
}

/// The calibration these answers amount to, or `None` when κ is undefined (a stratum with cells
/// has no answer, or one class on a side).
///
/// `stopped` is the futile ending. Its record is never trusted, and it always exists: when the
/// partial answers measure no κ (one class on a side, or a judge side the stop came too early to
/// reach), κ is recorded as the most the session could still have reached, which is a true bound
/// and is under the bar. That record carries no agreement rate when a side is unanswered.
pub(crate) fn record(s: &LabelSession, p: &Progress, stopped: bool) -> Option<CalibrationRecord> {
    let weighted = p.table(s);
    let bound = || {
        let rest: Vec<bool> = p.open.iter().map(|(_, pass)| *pass).collect();
        best_case_kappa(&p.pairs, &rest, &s.strata)
    };
    let measured = weighted.and_then(|t| t.kappa());
    let kappa = match measured {
        Some(k) => k,
        None if stopped => bound()?,
        None => return None,
    };
    let a = agreement(&p.values, s.threshold, BAR);
    let count = |f: fn(&IntervalPair) -> bool| p.pairs.iter().filter(|x| f(x)).count() as u32;
    let finite = |v: f64| if v.is_finite() { v } else { 0.0 };
    let n = p.answered();
    let (human_pass, judge_pass) = (count(|x| x.human_pass), count(|x| x.judge_pass));
    let interval = measured.and_then(|_| bootstrap_interval(&p.pairs, Some(&s.strata)));
    let mut rec = CalibrationRecord {
        id: new_id(),
        project_id: s.project_id.clone(),
        judge: s.judge.clone(),
        rubric_id: s.rubric_id.clone(),
        dataset_id: None,
        dataset_version: None,
        kappa,
        pearson: finite(a.pearson),
        mae: finite(a.mae),
        rmse: finite(a.rmse),
        n,
        kappa_bar: a.kappa_bar,
        trusted: false,
        provenance: CalibrationProvenance::ServerComputed,
        dimension: s.dimension.clone(),
        // Counts are the labels actually given, which is what the class minimums are about; the
        // agreement rate is the population-weighted one, like κ.
        evidence: Some(CalibrationEvidence {
            human_pass,
            human_fail: n - human_pass,
            judge_pass,
            judge_fail: n - judge_pass,
            threshold: Some(s.threshold),
            agreement: weighted.map(|t| (t.pass_pass + t.fail_fail) / t.total()),
            bias: Some(finite(a.bias)),
            // A sprint asks each judge once: no repeat runs, so no flip rate.
            repeatability: None,
            baseline: None,
        }),
        kappa_lo: interval.map(|(lo, _)| lo),
        kappa_hi: interval.map(|(_, hi)| hi),
        session_id: Some(s.id.clone()),
        // A sprint's answers are labels people entered.
        label_source: None,
        created_at: Timestamp::now(),
    };
    rec.recompute_trusted();
    // A judge that cannot clear the bar is recorded as such, whatever the partial κ reads.
    rec.trusted &= !stopped;
    Some(rec)
}

/// The result a caller sees.
///
/// `reveal` is false while a blind session is still open: the table and κ are withheld, because a
/// labeler who can read κ after every answer can stop when it looks good.
pub(crate) fn outcome(
    s: &LabelSession,
    p: &Progress,
    calibration: Option<CalibrationRecord>,
    not_recorded: Option<&str>,
    trust: JudgeTrustVerdict,
    reveal: bool,
) -> LabelSessionResult {
    let stopped = s.status == SessionStatus::Stopped;
    let weighted = reveal.then(|| p.table(s)).flatten();
    let kappa = weighted.and_then(|t| t.kappa());
    let interval = match (&calibration, kappa) {
        (Some(c), _) => c.interval(),
        (None, Some(k)) => bootstrap_interval(&p.pairs, Some(&s.strata))
            .map(|(lo, hi)| TrustInterval::new(k, lo, hi, p.answered(), BAR)),
        _ => None,
    };
    let next = if stopped || (p.remaining() > 0 && p.futile(s)) {
        NextStep::Stop
    } else if p.remaining() > 0 {
        NextStep::Continue
    } else {
        match &interval {
            Some(i) if i.decided == lighttrack_core::Decided::Trusted => NextStep::Decided,
            Some(i) if i.decided == lighttrack_core::Decided::Untrusted => NextStep::Stop,
            Some(i) => NextStep::Undecided {
                labels_to_decide: i.labels_to_decide,
            },
            None => NextStep::Undecided {
                labels_to_decide: None,
            },
        }
    };
    LabelSessionResult {
        answered: p.answered(),
        remaining: p.remaining(),
        table: weighted,
        kappa,
        interval,
        kappa_bar: BAR,
        recorded: calibration.is_some(),
        not_recorded: not_recorded.map(str::to_string),
        calibration,
        trust,
        next,
        labels_saved: stopped.then(|| p.remaining()),
    }
}
