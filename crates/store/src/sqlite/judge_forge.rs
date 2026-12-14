//! `Surface::JudgeForge`: label splits, the compare-and-set that opens a sealed half once, and
//! the trials tried against a split.
//!
//! `train_stock`, `sealed_result`, `candidate` and `evidence` are JSON read back whole.

use rusqlite::{params, Connection, ErrorCode, OptionalExtension, Row};

use lighttrack_core::{JudgeTrial, JudgeTrialKind, LabelSplit, SplitHalf, SplitUnseal};

use crate::codec::{fmt_ts, parse_ts};
use crate::{Result, StoreError};

const SPLIT_COLS: &str = "id, project_id, rubric_id, judge, benchmark_id, pairs_digest, train_n, \
     sealed_n, train_cases, sealed_cases, train_stock, unsealed_at, unsealed_trial_id, \
     sealed_result, accepted_rubric_id, created_at";
const TRIAL_COLS: &str = "id, project_id, split_id, kind, candidate, half, kappa, kappa_lo, \
     kappa_hi, n, evidence, cost_usd, created_at";

/// The page ceilings: a split's trials are a handful per request, and a rubric's splits fewer.
pub(crate) const MAX_SPLITS: usize = 200;
pub(crate) const MAX_TRIALS: usize = 1000;

fn conflict(e: rusqlite::Error, what: &str, id: &str) -> StoreError {
    match &e {
        rusqlite::Error::SqliteFailure(f, _) if f.code == ErrorCode::ConstraintViolation => {
            StoreError::Conflict(format!("{what} '{id}' already exists"))
        }
        _ => e.into(),
    }
}

pub(super) fn insert_split(conn: &Connection, s: &LabelSplit) -> Result<()> {
    conn.execute(
        &format!(
            "INSERT INTO label_splits ({SPLIT_COLS}) VALUES \
             (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16)"
        ),
        params![
            s.id,
            s.project_id,
            s.rubric_id,
            s.judge,
            s.benchmark_id,
            s.pairs_digest,
            s.train_n as i64,
            s.sealed_n as i64,
            s.train_cases as i64,
            s.sealed_cases as i64,
            serde_json::to_string(&s.train_stock)?,
            s.unsealed_at.map(fmt_ts),
            s.unsealed_trial_id,
            s.sealed_result
                .as_ref()
                .map(serde_json::to_string)
                .transpose()?,
            s.accepted_rubric_id,
            fmt_ts(s.created_at),
        ],
    )
    .map_err(|e| conflict(e, "label split", &s.id))?;
    Ok(())
}

pub(super) fn get_split(
    conn: &Connection,
    project: Option<&str>,
    id: &str,
) -> Result<Option<LabelSplit>> {
    let raw = conn
        .query_row(
            &format!(
                "SELECT {SPLIT_COLS} FROM label_splits WHERE id = ?1{}",
                super::scope_and(2)
            ),
            params![id, project],
            map_split,
        )
        .optional()?;
    raw.map(split_from).transpose()
}

pub(super) fn list_splits(
    conn: &Connection,
    project: Option<&str>,
    rubric_id: &str,
    limit: usize,
) -> Result<Vec<LabelSplit>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {SPLIT_COLS} FROM label_splits \
         WHERE rubric_id = ?2 AND (?1 IS NULL OR project_id = ?1) \
         ORDER BY created_at DESC, id DESC LIMIT ?3"
    ))?;
    let raws = stmt
        .query_map(
            params![project, rubric_id, limit.clamp(1, MAX_SPLITS) as i64],
            map_split,
        )?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    raws.into_iter().map(split_from).collect()
}

/// One statement: the row changes only while `unsealed_at` is still NULL, so the caller that sees
/// `true` is the only one whose result was stored.
pub(super) fn unseal(
    conn: &Connection,
    project: Option<&str>,
    id: &str,
    u: &SplitUnseal,
) -> Result<bool> {
    let changed = conn.execute(
        &format!(
            "UPDATE label_splits SET unsealed_at = ?3, unsealed_trial_id = ?4, sealed_result = ?5 \
             WHERE id = ?1 AND unsealed_at IS NULL{}",
            super::scope_and(2)
        ),
        params![
            id,
            project,
            fmt_ts(u.at),
            u.trial_id,
            serde_json::to_string(&u.result)?,
        ],
    )?;
    Ok(changed == 1)
}

/// One statement: only an unsealed split that has not been accepted takes the rubric id.
pub(super) fn accept(
    conn: &Connection,
    project: Option<&str>,
    id: &str,
    rubric_id: &str,
) -> Result<bool> {
    let changed = conn.execute(
        &format!(
            "UPDATE label_splits SET accepted_rubric_id = ?3 WHERE id = ?1 \
             AND unsealed_at IS NOT NULL AND accepted_rubric_id IS NULL{}",
            super::scope_and(2)
        ),
        params![id, project, rubric_id],
    )?;
    Ok(changed == 1)
}

pub(super) fn insert_trial(conn: &Connection, t: &JudgeTrial) -> Result<()> {
    conn.execute(
        &format!(
            "INSERT INTO judge_trials ({TRIAL_COLS}) VALUES \
             (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13)"
        ),
        params![
            t.id,
            t.project_id,
            t.split_id,
            t.kind.as_str(),
            serde_json::to_string(&t.candidate)?,
            t.half.as_str(),
            t.kappa,
            t.kappa_lo,
            t.kappa_hi,
            t.n as i64,
            t.evidence.as_ref().map(serde_json::to_string).transpose()?,
            t.cost_usd,
            fmt_ts(t.created_at),
        ],
    )
    .map_err(|e| conflict(e, "judge trial", &t.id))?;
    Ok(())
}

pub(super) fn list_trials(
    conn: &Connection,
    project: Option<&str>,
    split_id: &str,
) -> Result<Vec<JudgeTrial>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {TRIAL_COLS} FROM judge_trials \
         WHERE split_id = ?2 AND (?1 IS NULL OR project_id = ?1) \
         ORDER BY created_at, id LIMIT ?3"
    ))?;
    let raws = stmt
        .query_map(params![project, split_id, MAX_TRIALS as i64], map_trial)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    raws.into_iter().map(trial_from).collect()
}

struct RawSplit {
    head: (String, String, String, String, Option<String>, String),
    counts: (i64, i64, i64, i64),
    train_stock: String,
    seal: (Option<String>, Option<String>, Option<String>),
    tail: (Option<String>, String),
}

fn map_split(r: &Row) -> rusqlite::Result<RawSplit> {
    Ok(RawSplit {
        head: (
            r.get(0)?,
            r.get(1)?,
            r.get(2)?,
            r.get(3)?,
            r.get(4)?,
            r.get(5)?,
        ),
        counts: (r.get(6)?, r.get(7)?, r.get(8)?, r.get(9)?),
        train_stock: r.get(10)?,
        seal: (r.get(11)?, r.get(12)?, r.get(13)?),
        tail: (r.get(14)?, r.get(15)?),
    })
}

fn split_from(r: RawSplit) -> Result<LabelSplit> {
    let count = |v: i64| v.max(0) as u32;
    Ok(LabelSplit {
        id: r.head.0,
        project_id: r.head.1,
        rubric_id: r.head.2,
        judge: r.head.3,
        benchmark_id: r.head.4,
        pairs_digest: r.head.5,
        train_n: count(r.counts.0),
        sealed_n: count(r.counts.1),
        train_cases: count(r.counts.2),
        sealed_cases: count(r.counts.3),
        train_stock: serde_json::from_str(&r.train_stock)?,
        unsealed_at: r.seal.0.as_deref().map(parse_ts).transpose()?,
        unsealed_trial_id: r.seal.1,
        sealed_result: r.seal.2.as_deref().map(serde_json::from_str).transpose()?,
        accepted_rubric_id: r.tail.0,
        created_at: parse_ts(&r.tail.1)?,
    })
}

type RawTrial = (
    (String, String, String, String, String, String),
    (f64, Option<f64>, Option<f64>, i64),
    (Option<String>, Option<f64>, String),
);

fn map_trial(r: &Row) -> rusqlite::Result<RawTrial> {
    Ok((
        (
            r.get(0)?,
            r.get(1)?,
            r.get(2)?,
            r.get(3)?,
            r.get(4)?,
            r.get(5)?,
        ),
        (r.get(6)?, r.get(7)?, r.get(8)?, r.get(9)?),
        (r.get(10)?, r.get(11)?, r.get(12)?),
    ))
}

/// The kind a stored trial names. An unknown one is an error, never a guess: a `judge_model`
/// trial read as a threshold would be accepted as a pass line.
fn trial_kind(s: &str, id: &str) -> Result<JudgeTrialKind> {
    JudgeTrialKind::parse(s)
        .ok_or_else(|| StoreError::Other(format!("judge trial '{id}' has unknown kind '{s}'")))
}

fn trial_from((head, num, tail): RawTrial) -> Result<JudgeTrial> {
    Ok(JudgeTrial {
        kind: trial_kind(&head.3, &head.0)?,
        id: head.0,
        project_id: head.1,
        split_id: head.2,
        candidate: serde_json::from_str(&head.4)?,
        half: SplitHalf::parse(&head.5),
        kappa: num.0,
        kappa_lo: num.1,
        kappa_hi: num.2,
        n: num.3.max(0) as u32,
        evidence: tail.0.as_deref().map(serde_json::from_str).transpose()?,
        cost_usd: tail.1,
        created_at: parse_ts(&tail.2)?,
    })
}
