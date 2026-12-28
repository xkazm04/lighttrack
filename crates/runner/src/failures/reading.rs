//! The reading loop: a note per trace, notes into modes, until new traces stop adding any.

use std::collections::{BTreeMap, BTreeSet};

use anyhow::{bail, Result};
use lighttrack_core::FailureMode;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::ask::{Answer, AskError, Asker, GIVE_UP_AFTER};
use super::group::{self, Dropped, ModeDraft};
use super::prompts;
use super::source::TraceText;
use crate::util::{parallel_map, short};

/// Notes placed per grouping call.
const BATCH: usize = 10;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Note {
    went_wrong: bool,
    note: String,
}

fn parse_note(v: &Value) -> Result<Note, String> {
    let n: Note = serde_json::from_value(v.clone()).map_err(|e| e.to_string())?;
    if n.went_wrong && n.note.trim().is_empty() {
        return Err("a run that went wrong needs a note saying how".into());
    }
    Ok(n)
}

/// What a reading produced.
#[derive(Debug, Default)]
pub(crate) struct Reading {
    pub(crate) modes: Vec<FailureMode>,
    pub(crate) traces_read: u32,
    pub(crate) went_wrong: u32,
    pub(crate) last_new_mode_at: Option<u32>,
    /// Traces that got no usable note. Not part of `traces_read`.
    pub(crate) failed: Vec<String>,
    pub(crate) saturated: bool,
    /// Traces read since one last added a mode.
    pub(crate) quiet: u32,
    pub(crate) dropped: Dropped,
    /// Modes past the number one list may hold, least supported first to go.
    pub(crate) over_limit: Vec<String>,
}

/// Where position `at` falls among the traces that were really read.
fn rank(read: &BTreeMap<u32, String>, at: Option<u32>) -> u32 {
    at.map_or(0, |at| read.range(..=at).count() as u32)
}

/// Read `traces` in order and name what goes wrong in them. Stops once `saturate_after`
/// consecutive traces have added no mode. Any stop that would leave the list half-read is an
/// error: the answers are on disk, and the same command goes on from them.
pub(crate) fn read(
    asker: &Asker,
    traces: &[TraceText],
    saturate_after: usize,
    jobs: usize,
) -> Result<Reading> {
    let mut out = Reading::default();
    let mut modes: Vec<ModeDraft> = Vec::new();
    // Keyed by place in `traces`, not by how many succeeded, so a trace that fails now and works
    // on the next run does not renumber the notes of every other one.
    let mut read: BTreeMap<u32, String> = BTreeMap::new();
    let mut failed_in_a_row = 0;
    let step = BATCH.min(saturate_after.max(1));
    for (b, batch) in traces.chunks(step).enumerate() {
        let notes = parallel_map(batch.len(), jobs, |i| {
            asker.ask(
                &prompts::note(&batch[i].trace_id, &batch[i].text),
                parse_note,
            )
        });
        let mut wrong: Vec<(u32, String)> = Vec::new();
        for (i, (t, answer)) in batch.iter().zip(notes).enumerate() {
            let at = (b * step + i + 1) as u32;
            match answer {
                Ok(n) => {
                    failed_in_a_row = 0;
                    read.insert(at, t.trace_id.clone());
                    if n.value.went_wrong {
                        wrong.push((at, n.value.note));
                    }
                }
                Err(AskError::Halted) => bail!(asker.halted_message()),
                Err(AskError::Failed { why, fatal: true }) => {
                    bail!("the model cannot be used: {why}. Finished answers are saved")
                }
                Err(AskError::Failed { why, .. }) => {
                    eprintln!("  ! trace {} not read: {why}", short(&t.trace_id));
                    out.failed.push(t.trace_id.clone());
                    failed_in_a_row += 1;
                    if failed_in_a_row >= GIVE_UP_AFTER {
                        bail!("stopped, {failed_in_a_row} traces in a row got no usable note");
                    }
                }
            }
        }
        out.went_wrong += wrong.len() as u32;
        if !wrong.is_empty() {
            place(asker, &mut modes, &wrong, &mut out.dropped)?;
        }
        out.traces_read = read.len() as u32;
        let last_new = rank(&read, group::last_new_mode_at(&modes));
        out.quiet = out.traces_read - last_new;
        if out.quiet as usize >= saturate_after {
            out.saturated = true;
            break;
        }
    }
    if read.is_empty() {
        bail!(
            "none of the {} trace(s) got a usable note, so nothing is known about them",
            traces.len()
        );
    }
    if modes.len() > 1 {
        let merging = finish_ask(
            asker,
            asker.ask(&prompts::merge(&modes), group::parse_merging),
        )?;
        modes = group::apply_merging(modes, merging);
    }
    out.last_new_mode_at = group::last_new_mode_at(&modes).map(|at| rank(&read, Some(at)));
    (out.modes, out.over_limit) = group::finish(modes, &read);
    Ok(out)
}

fn place(
    asker: &Asker,
    modes: &mut Vec<ModeDraft>,
    wrong: &[(u32, String)],
    dropped: &mut Dropped,
) -> Result<()> {
    let shown: BTreeSet<u32> = wrong.iter().map(|(n, _)| *n).collect();
    let notes: Vec<(u32, &str)> = wrong.iter().map(|(n, t)| (*n, t.as_str())).collect();
    let asked = asker.ask(&prompts::group(modes, &notes), |v| {
        group::parse_placing(v, modes, &shown)
    });
    let d = group::apply_grouping(modes, &shown, finish_ask(asker, asked)?);
    dropped.invented_notes += d.invented_notes;
    dropped.unsupported_modes += d.unsupported_modes;
    dropped.unplaced_notes += d.unplaced_notes;
    Ok(())
}

/// A grouping answer the run cannot go on without.
fn finish_ask<T>(asker: &Asker, a: Result<Answer<T>, AskError>) -> Result<T> {
    match a {
        Ok(a) => Ok(a.value),
        Err(AskError::Halted) => bail!(asker.halted_message()),
        Err(AskError::Failed { why, .. }) => bail!(
            "the notes could not be grouped: {why}. The notes are saved; run the same command \
             again to retry only this step"
        ),
    }
}
