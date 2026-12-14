//! Which two runs a diff compares: the ones the URL names, ordered so A is the older, or a default
//! pair when it names fewer than two.

use lighttrack_core::BenchmarkRun;

use super::data::{UiError, UiResult};
use super::model;

/// What the diff opens with when the URL names no runs: the newest finished run that has an earlier
/// finished run of the same target, against that run; else simply the newest two.
pub(crate) fn default_pair(runs: &[BenchmarkRun]) -> Option<(&BenchmarkRun, &BenchmarkRun)> {
    let mut newest: Vec<&BenchmarkRun> = runs.iter().collect();
    newest.sort_by_key(|r| std::cmp::Reverse(r.started_at));
    let same_target = newest
        .iter()
        .filter(|b| b.finished_at.is_some())
        .find_map(|b| model::previous_of(runs, b).map(|a| (a, *b)));
    let newest_two = match newest.as_slice() {
        [b, a, ..] => Some((*a, *b)),
        _ => None,
    };
    same_target.or(newest_two)
}

pub(crate) enum Miss {
    NeedTwo,
    Same,
}

/// The two runs the URL names, ordered so A is the older one.
pub(crate) fn pick<'a>(
    runs: &'a [BenchmarkRun],
    a: Option<&str>,
    b: Option<&str>,
) -> UiResult<Result<(&'a BenchmarkRun, &'a BenchmarkRun), Miss>> {
    let find = |id: &str| {
        runs.iter()
            .find(|r| r.id == id)
            .ok_or_else(|| UiError::NotFound(format!("run '{id}' not found on this benchmark")))
    };
    let (x, y) = match (a, b) {
        (Some(a), Some(b)) => (find(a)?, find(b)?),
        (Some(one), None) | (None, Some(one)) => {
            let run = find(one)?;
            let other = model::previous_of(runs, run).or_else(|| {
                runs.iter()
                    .filter(|r| r.id != run.id)
                    .max_by_key(|r| r.started_at)
            });
            match other {
                Some(o) => (o, run),
                None => return Ok(Err(Miss::NeedTwo)),
            }
        }
        (None, None) => match default_pair(runs) {
            Some(p) => p,
            None => return Ok(Err(Miss::NeedTwo)),
        },
    };
    if x.id == y.id {
        return Ok(Err(Miss::Same));
    }
    Ok(Ok(if x.started_at <= y.started_at {
        (x, y)
    } else {
        (y, x)
    }))
}
