//! Turning grouping answers into a list of modes. Pure: a mode exists only while a trace that was
//! actually read supports it, and a mode the model forgets is kept rather than lost.

use std::collections::{BTreeMap, BTreeSet};

use lighttrack_core::failure_modes_check::{MAX_MODE_EXCLUSIONS, MAX_MODE_KEY, MAX_MODE_TEXT};
use lighttrack_core::{FailureMode, MAX_FAILURE_MODES, MAX_MODE_EXAMPLES};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// A mode under construction. Traces are held by reading position; their ids are filled in at the
/// end, by this program and never by the model.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct ModeDraft {
    pub(crate) mode: FailureMode,
    pub(crate) seen_at: BTreeSet<u32>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(crate) struct NamedMode {
    pub(crate) key: String,
    pub(crate) title: String,
    pub(crate) definition: String,
    #[serde(default)]
    pub(crate) exclusions: Vec<String>,
    #[serde(default)]
    pub(crate) merges: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Assignment {
    pub(crate) note: u32,
    pub(crate) mode: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(crate) struct Grouping {
    pub(crate) assignments: Vec<Assignment>,
    pub(crate) new_modes: Vec<NamedMode>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(crate) struct Merging {
    pub(crate) modes: Vec<NamedMode>,
}

/// What an answer contained that could not be used.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Dropped {
    /// Citations of notes the model was not shown.
    pub(crate) invented_notes: usize,
    /// New modes no shown note supports.
    pub(crate) unsupported_modes: usize,
    /// Notes the answer left out, or put under a mode that does not exist.
    pub(crate) unplaced_notes: usize,
}

/// Lowercase kebab-case, the one spelling a key has.
pub(crate) fn kebab(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    out.truncate(MAX_MODE_KEY);
    out.trim_end_matches('-').to_string()
}

fn cleaned(m: &mut NamedMode) -> Result<(), String> {
    m.key = kebab(&m.key);
    if m.key.is_empty() || m.title.trim().is_empty() || m.definition.trim().is_empty() {
        return Err("a mode needs a key, a title and a definition".into());
    }
    m.exclusions.retain(|x| !x.trim().is_empty());
    // The API refuses more. Checked while the answer can still be repaired: found at the post, it
    // would refuse a draft already paid for.
    let texts = m.exclusions.iter().chain([&m.title, &m.definition]);
    if m.exclusions.len() > MAX_MODE_EXCLUSIONS
        || texts.into_iter().any(|t| t.len() > MAX_MODE_TEXT)
    {
        return Err(format!("mode '{}' is too long", m.key));
    }
    Ok(())
}

pub(crate) fn parse_grouping(v: &Value) -> Result<Grouping, String> {
    let mut g: Grouping = serde_json::from_value(v.clone()).map_err(|e| e.to_string())?;
    g.new_modes.iter_mut().try_for_each(cleaned)?;
    for a in &mut g.assignments {
        a.mode = kebab(&a.mode);
    }
    Ok(g)
}

/// [`parse_grouping`], refusing an answer that puts none of the `shown` notes under a mode that
/// exists. Those notes say something went wrong, so accepting it would end in an empty list that
/// reads as "nothing did", and saving it would answer every rerun the same way.
pub(crate) fn parse_placing(
    v: &Value,
    modes: &[ModeDraft],
    shown: &BTreeSet<u32>,
) -> Result<Grouping, String> {
    let g = parse_grouping(v)?;
    let named = |key: &str| {
        modes.iter().any(|m| m.mode.key == key) || g.new_modes.iter().any(|m| m.key == key)
    };
    if !g
        .assignments
        .iter()
        .any(|a| shown.contains(&a.note) && named(&a.mode))
    {
        return Err("no note was assigned to a kind of failure that is listed".into());
    }
    Ok(g)
}

pub(crate) fn parse_merging(v: &Value) -> Result<Merging, String> {
    let mut m: Merging = serde_json::from_value(v.clone()).map_err(|e| e.to_string())?;
    if m.modes.is_empty() {
        return Err("the merged list is empty".into());
    }
    m.modes.iter_mut().try_for_each(cleaned)?;
    for mode in &mut m.modes {
        for k in &mut mode.merges {
            *k = kebab(k);
        }
    }
    Ok(m)
}

fn draft(m: NamedMode) -> ModeDraft {
    ModeDraft {
        mode: FailureMode {
            key: m.key,
            title: m.title,
            definition: m.definition,
            exclusions: m.exclusions,
            example_trace_ids: Vec::new(),
        },
        seen_at: BTreeSet::new(),
    }
}

/// Fold one batch's answer in. `shown` holds the positions of the notes the model was given.
pub(crate) fn apply_grouping(
    modes: &mut Vec<ModeDraft>,
    shown: &BTreeSet<u32>,
    g: Grouping,
) -> Dropped {
    let mut dropped = Dropped::default();
    let before = modes.len();
    for m in g.new_modes {
        // A "new" mode under a key already in use is the existing one: its definition stands.
        if !modes.iter().any(|x| x.mode.key == m.key) {
            modes.push(draft(m));
        }
    }
    let mut placed = BTreeSet::new();
    for a in g.assignments {
        if !shown.contains(&a.note) {
            dropped.invented_notes += 1;
        } else if let Some(m) = modes.iter_mut().find(|m| m.mode.key == a.mode) {
            m.seen_at.insert(a.note);
            placed.insert(a.note);
        }
    }
    dropped.unplaced_notes = shown.difference(&placed).count();
    let named = modes.len();
    let mut i = 0;
    modes.retain(|m| {
        i += 1;
        i <= before || !m.seen_at.is_empty()
    });
    dropped.unsupported_modes = named - modes.len();
    dropped
}

/// Fold the merged list back onto the modes it was made from. Entries that replace nothing are
/// invented and dropped; a mode no entry replaces is kept as it was.
pub(crate) fn apply_merging(modes: Vec<ModeDraft>, m: Merging) -> Vec<ModeDraft> {
    let mut left: BTreeMap<String, ModeDraft> =
        modes.into_iter().map(|d| (d.mode.key.clone(), d)).collect();
    let mut out: Vec<ModeDraft> = Vec::new();
    for mut named in m.modes {
        let replaces = std::mem::take(&mut named.merges);
        let mut d = draft(named);
        for k in replaces {
            if let Some(old) = left.remove(&k) {
                d.seen_at.extend(old.seen_at);
            }
        }
        if d.seen_at.is_empty() {
            continue;
        }
        match out.iter_mut().find(|x| x.mode.key == d.mode.key) {
            Some(same) => same.seen_at.extend(d.seen_at),
            None => out.push(d),
        }
    }
    for (key, d) in left {
        match out.iter_mut().find(|x| x.mode.key == key) {
            Some(same) => same.seen_at.extend(d.seen_at),
            None => out.push(d),
        }
    }
    out
}

/// The reading position at which the newest mode first appeared.
pub(crate) fn last_new_mode_at(modes: &[ModeDraft]) -> Option<u32> {
    modes
        .iter()
        .filter_map(|m| m.seen_at.first())
        .max()
        .copied()
}

/// The finished list, best supported first, with real trace ids as examples; and the keys of any
/// modes past the limit a taxonomy may hold.
pub(crate) fn finish(
    mut modes: Vec<ModeDraft>,
    read: &BTreeMap<u32, String>,
) -> (Vec<FailureMode>, Vec<String>) {
    modes.sort_by_key(|m| {
        (
            std::cmp::Reverse(m.seen_at.len()),
            m.seen_at.first().copied(),
        )
    });
    let over = modes.split_off(modes.len().min(MAX_FAILURE_MODES));
    let kept = modes
        .into_iter()
        .map(|d| FailureMode {
            example_trace_ids: d
                .seen_at
                .iter()
                .filter_map(|n| read.get(n).cloned())
                .take(MAX_MODE_EXAMPLES)
                .collect(),
            ..d.mode
        })
        .collect();
    (kept, over.into_iter().map(|d| d.mode.key).collect())
}
