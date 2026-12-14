//! `Surface::JudgeForge`: label splits, the compare-and-set that opens a sealed half once, and
//! the trials tried against a split. JSON travels as strings in TEXT columns, as on SQLite.

use sqlx::postgres::{PgPool, PgRow};
use sqlx::Row;

use lighttrack_core::{JudgeTrial, JudgeTrialKind, LabelSplit, SplitHalf, SplitUnseal};
use lighttrack_store::{Result, StoreError};

use crate::util::{fmt_ts, parse_ts, pgerr};

const SPLIT_COLS: &str = "id, project_id, rubric_id, judge, benchmark_id, pairs_digest, train_n, \
     sealed_n, train_cases, sealed_cases, train_stock, unsealed_at, unsealed_trial_id, \
     sealed_result, accepted_rubric_id, created_at";
const TRIAL_COLS: &str = "id, project_id, split_id, kind, candidate, half, kappa, kappa_lo, \
     kappa_hi, n, evidence, cost_usd, created_at";

/// Mirror the SQLite backend's page ceilings.
const MAX_SPLITS: usize = 200;
const MAX_TRIALS: usize = 1000;

fn conflict(e: sqlx::Error, what: &str, id: &str) -> StoreError {
    match &e {
        sqlx::Error::Database(db) if db.code().as_deref() == Some("23505") => {
            StoreError::Conflict(format!("{what} '{id}' already exists"))
        }
        _ => pgerr(e),
    }
}

pub(crate) async fn insert_split(pool: &PgPool, s: &LabelSplit) -> Result<()> {
    sqlx::query(&format!(
        "INSERT INTO label_splits ({SPLIT_COLS}) VALUES \
         ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16)"
    ))
    .bind(s.id.clone())
    .bind(s.project_id.clone())
    .bind(s.rubric_id.clone())
    .bind(s.judge.clone())
    .bind(s.benchmark_id.clone())
    .bind(s.pairs_digest.clone())
    .bind(s.train_n as i32)
    .bind(s.sealed_n as i32)
    .bind(s.train_cases as i32)
    .bind(s.sealed_cases as i32)
    .bind(serde_json::to_string(&s.train_stock)?)
    .bind(s.unsealed_at.map(fmt_ts))
    .bind(s.unsealed_trial_id.clone())
    .bind(
        s.sealed_result
            .as_ref()
            .map(serde_json::to_string)
            .transpose()?,
    )
    .bind(s.accepted_rubric_id.clone())
    .bind(fmt_ts(s.created_at))
    .execute(pool)
    .await
    .map_err(|e| conflict(e, "label split", &s.id))?;
    Ok(())
}

pub(crate) async fn get_split(
    pool: &PgPool,
    project: Option<&str>,
    id: &str,
) -> Result<Option<LabelSplit>> {
    let row = sqlx::query(&format!(
        "SELECT {SPLIT_COLS} FROM label_splits \
         WHERE id = $1 AND ($2::text IS NULL OR project_id = $2)"
    ))
    .bind(id.to_string())
    .bind(project.map(str::to_string))
    .fetch_optional(pool)
    .await
    .map_err(pgerr)?;
    row.as_ref().map(split_from).transpose()
}

pub(crate) async fn list_splits(
    pool: &PgPool,
    project: Option<&str>,
    rubric_id: &str,
    limit: usize,
) -> Result<Vec<LabelSplit>> {
    let rows = sqlx::query(&format!(
        "SELECT {SPLIT_COLS} FROM label_splits \
         WHERE rubric_id = $2 AND ($1::text IS NULL OR project_id = $1) \
         ORDER BY created_at DESC, id DESC LIMIT $3"
    ))
    .bind(project.map(str::to_string))
    .bind(rubric_id.to_string())
    .bind(limit.clamp(1, MAX_SPLITS) as i64)
    .fetch_all(pool)
    .await
    .map_err(pgerr)?;
    rows.iter().map(split_from).collect()
}

/// One statement: the row changes only while `unsealed_at` is still NULL, so the caller that sees
/// `true` is the only one whose result was stored, on any number of replicas.
pub(crate) async fn unseal(
    pool: &PgPool,
    project: Option<&str>,
    id: &str,
    u: &SplitUnseal,
) -> Result<bool> {
    let done = sqlx::query(
        "UPDATE label_splits SET unsealed_at = $3, unsealed_trial_id = $4, sealed_result = $5 \
         WHERE id = $1 AND unsealed_at IS NULL AND ($2::text IS NULL OR project_id = $2)",
    )
    .bind(id.to_string())
    .bind(project.map(str::to_string))
    .bind(fmt_ts(u.at))
    .bind(u.trial_id.clone())
    .bind(serde_json::to_string(&u.result)?)
    .execute(pool)
    .await
    .map_err(pgerr)?;
    Ok(done.rows_affected() == 1)
}

/// One statement: only an unsealed split that has not been accepted takes the rubric id.
pub(crate) async fn accept(
    pool: &PgPool,
    project: Option<&str>,
    id: &str,
    rubric_id: &str,
) -> Result<bool> {
    let done = sqlx::query(
        "UPDATE label_splits SET accepted_rubric_id = $3 WHERE id = $1 \
         AND unsealed_at IS NOT NULL AND accepted_rubric_id IS NULL \
         AND ($2::text IS NULL OR project_id = $2)",
    )
    .bind(id.to_string())
    .bind(project.map(str::to_string))
    .bind(rubric_id.to_string())
    .execute(pool)
    .await
    .map_err(pgerr)?;
    Ok(done.rows_affected() == 1)
}

pub(crate) async fn insert_trial(pool: &PgPool, t: &JudgeTrial) -> Result<()> {
    sqlx::query(&format!(
        "INSERT INTO judge_trials ({TRIAL_COLS}) VALUES \
         ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13)"
    ))
    .bind(t.id.clone())
    .bind(t.project_id.clone())
    .bind(t.split_id.clone())
    .bind(t.kind.as_str())
    .bind(serde_json::to_string(&t.candidate)?)
    .bind(t.half.as_str())
    .bind(t.kappa)
    .bind(t.kappa_lo)
    .bind(t.kappa_hi)
    .bind(t.n as i32)
    .bind(t.evidence.as_ref().map(serde_json::to_string).transpose()?)
    .bind(t.cost_usd)
    .bind(fmt_ts(t.created_at))
    .execute(pool)
    .await
    .map_err(|e| conflict(e, "judge trial", &t.id))?;
    Ok(())
}

pub(crate) async fn list_trials(
    pool: &PgPool,
    project: Option<&str>,
    split_id: &str,
) -> Result<Vec<JudgeTrial>> {
    let rows = sqlx::query(&format!(
        "SELECT {TRIAL_COLS} FROM judge_trials \
         WHERE split_id = $2 AND ($1::text IS NULL OR project_id = $1) \
         ORDER BY created_at, id LIMIT $3"
    ))
    .bind(project.map(str::to_string))
    .bind(split_id.to_string())
    .bind(MAX_TRIALS as i64)
    .fetch_all(pool)
    .await
    .map_err(pgerr)?;
    rows.iter().map(trial_from).collect()
}

fn split_from(r: &PgRow) -> Result<LabelSplit> {
    let text = |i: usize| -> Result<String> { r.try_get(i).map_err(pgerr) };
    let opt = |i: usize| -> Result<Option<String>> { r.try_get(i).map_err(pgerr) };
    let count =
        |i: usize| -> Result<u32> { Ok(r.try_get::<i32, _>(i).map_err(pgerr)?.max(0) as u32) };
    Ok(LabelSplit {
        id: text(0)?,
        project_id: text(1)?,
        rubric_id: text(2)?,
        judge: text(3)?,
        benchmark_id: opt(4)?,
        pairs_digest: text(5)?,
        train_n: count(6)?,
        sealed_n: count(7)?,
        train_cases: count(8)?,
        sealed_cases: count(9)?,
        train_stock: serde_json::from_str(&text(10)?)?,
        unsealed_at: opt(11)?.as_deref().map(parse_ts).transpose()?,
        unsealed_trial_id: opt(12)?,
        sealed_result: opt(13)?.as_deref().map(serde_json::from_str).transpose()?,
        accepted_rubric_id: opt(14)?,
        created_at: parse_ts(&text(15)?)?,
    })
}

fn trial_from(r: &PgRow) -> Result<JudgeTrial> {
    let text = |i: usize| -> Result<String> { r.try_get(i).map_err(pgerr) };
    let real = |i: usize| -> Result<Option<f64>> { r.try_get(i).map_err(pgerr) };
    let (id, kind) = (text(0)?, text(3)?);
    Ok(JudgeTrial {
        // An unknown kind is an error, never a guess: see the SQLite backend.
        kind: JudgeTrialKind::parse(&kind).ok_or_else(|| {
            StoreError::Other(format!("judge trial '{id}' has unknown kind '{kind}'"))
        })?,
        id,
        project_id: text(1)?,
        split_id: text(2)?,
        candidate: serde_json::from_str(&text(4)?)?,
        half: SplitHalf::parse(&text(5)?),
        kappa: r.try_get(6).map_err(pgerr)?,
        kappa_lo: real(7)?,
        kappa_hi: real(8)?,
        n: r.try_get::<i32, _>(9).map_err(pgerr)?.max(0) as u32,
        evidence: r
            .try_get::<Option<String>, _>(10)
            .map_err(pgerr)?
            .as_deref()
            .map(serde_json::from_str)
            .transpose()?,
        cost_usd: real(11)?,
        created_at: parse_ts(&text(12)?)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::util::select_list_names;

    /// The row readers read by position, so the column order is load-bearing.
    #[test]
    fn the_select_lists_match_the_positional_reads() {
        let split = select_list_names(SPLIT_COLS);
        assert_eq!(split.len(), 16);
        assert_eq!(split[5], "pairs_digest");
        assert_eq!(split[10], "train_stock");
        assert_eq!(split[13], "sealed_result");
        assert_eq!(split[15], "created_at");
        let trial = select_list_names(TRIAL_COLS);
        assert_eq!(trial.len(), 13);
        assert_eq!(trial[3], "kind");
        assert_eq!(trial[5], "half");
        assert_eq!(trial[9], "n");
        assert_eq!(trial[12], "created_at");
    }
}
