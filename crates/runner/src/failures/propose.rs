//! `failures propose`: read traces, name what goes wrong, and post the list as a draft.
//!
//! It never freezes. A draft tags nothing until someone has read it, and a list already frozen
//! under the same name stays in force: this one becomes the next version beside it.

use std::collections::HashMap;
use std::path::Path;

use anyhow::{bail, Context, Result};
use lighttrack_core::{FailureTaxonomy, TaxonomyStatus};
use lighttrack_engine::EngineConfig;
use serde_json::Value;

use super::ask::{Asker, Question};
use super::reading::{self, Reading};
use super::saved::{digest, Saved};
use super::select::{choose, reading_order, Candidate, Look};
use super::source::{self, TraceText};
use super::{prompts, taxonomy};
use crate::cli::Cli;
use crate::http::post;

/// Longest list name the API takes, in bytes.
const MAX_NAME_BYTES: usize = 200;
/// Settled traces looked through for failing ones, per trace the run may read.
const WINDOW_PER_TRACE: usize = 5;

pub(crate) struct ProposeArgs<'a> {
    pub(crate) project: &'a str,
    pub(crate) name: &'a str,
    pub(crate) max_traces: usize,
    pub(crate) random_share: f64,
    pub(crate) saturate_after: usize,
    pub(crate) model: &'a str,
    pub(crate) from_file: Option<&'a str>,
    pub(crate) out: Option<&'a str>,
    pub(crate) plan: bool,
}

/// Run it. Returns the draft, or `None` when there was nothing to propose (or `--plan`).
pub(crate) fn run(
    cli: &Cli,
    http: &reqwest::blocking::Client,
    engine: &EngineConfig,
    state: &Path,
    a: &ProposeArgs,
) -> Result<Option<FailureTaxonomy>> {
    if a.name.trim().is_empty() || a.name.len() > MAX_NAME_BYTES {
        bail!("--name must be non-blank and at most {MAX_NAME_BYTES} bytes");
    }
    let saved = Saved::load(state, &format!("propose-{}-{}", a.project, a.name))?;
    let share = a.random_share.to_string();
    let run_key = digest(&[a.project, a.name, &a.max_traces.to_string(), &share]);
    // Asked before anything is paid for: it also proves this API has the routes at all.
    let existing = match a.from_file {
        Some(_) => Vec::new(),
        None => taxonomy::list(cli, http, a.project)?,
    };
    let (traces, pinned) = match a.from_file {
        Some(path) => (from_file(path, a.max_traces)?, true),
        None => from_api(cli, http, a, saved.picks(&run_key))?,
    };
    if traces.is_empty() {
        println!(
            "nothing to read: no settled trace in '{}' stored any input or output",
            a.project
        );
        return Ok(None);
    }
    let prices = super::prices(cli, http, a.from_file.is_some());
    let asker = Asker::new(engine, a.model, prices, cli.max_cost, saved);
    let questions: Vec<Question> = traces
        .iter()
        .map(|t| prompts::note(&t.trace_id, &t.text))
        .collect();
    let then = format!(
        ", plus one short grouping call per batch and one at the end. Stops early after {} \
         traces in a row add no new mode",
        a.saturate_after
    );
    if !super::cleared(&asker, &questions, &then, a.plan)? {
        return Ok(None);
    }
    drop(questions);
    asker.saved.open()?;
    if !pinned {
        let ids: Vec<String> = traces.iter().map(|t| t.trace_id.clone()).collect();
        asker.saved.save_picks(&run_key, &ids)?;
    }

    let read = reading::read(&asker, &traces, a.saturate_after, cli.jobs);
    println!("{}", asker.spend_line());
    let read = read?;
    report(&read, traces.len(), a.saturate_after);
    if read.modes.is_empty() {
        println!("no draft written: nothing went wrong in the traces read");
        asker.saved.done(&run_key)?;
        return Ok(None);
    }
    let mut draft = FailureTaxonomy {
        id: String::new(),
        project_id: a.project.to_string(),
        name: a.name.to_string(),
        version: 0,
        status: TaxonomyStatus::Draft,
        modes: read.modes,
        traces_read: read.traces_read,
        last_new_mode_at: read.last_new_mode_at,
        proposed_by: a.model.to_string(),
        created_at: lighttrack_core::time::Timestamp::now(),
        frozen_at: None,
        frozen_by: None,
    };
    if a.from_file.is_none() {
        draft = send(cli, http, &draft).with_context(|| {
            "the draft was not stored; every answer is saved, so the same command posts it again \
             without asking the model"
        })?;
        asker.saved.done(&run_key)?;
    }
    if let Some(out) = a.out {
        std::fs::write(out, serde_json::to_string_pretty(&draft)? + "\n")
            .with_context(|| format!("writing {out}"))?;
        println!("draft written to {out}");
    }
    if a.from_file.is_none() {
        println!("{}", next_step(&draft, &existing));
    }
    Ok(Some(draft))
}

fn from_file(path: &str, max: usize) -> Result<Vec<TraceText>> {
    let (traces, empty) = source::from_file(path)?;
    if empty > 0 {
        println!("{empty} line(s) had no text to read");
    }
    let order = reading_order(traces.iter().map(|t| t.trace_id.as_str()));
    let mut by_id: HashMap<String, TraceText> = traces
        .into_iter()
        .map(|t| (t.trace_id.clone(), t))
        .collect();
    let chosen = order.iter().take(max).filter_map(|id| by_id.remove(id));
    Ok(chosen.collect())
}

/// The traces to read, and whether they are an unfinished run's own choice.
fn from_api(
    cli: &Cli,
    http: &reqwest::blocking::Client,
    a: &ProposeArgs,
    picks: Option<&[String]>,
) -> Result<(Vec<TraceText>, bool)> {
    let mut texts: HashMap<String, TraceText> = HashMap::new();
    let mut looks: HashMap<String, Look> = HashMap::new();
    let (mut no_text, mut unreadable) = (0usize, 0usize);
    let mut look = |id: &str| {
        *looks.entry(id.to_string()).or_insert_with(|| {
            match source::fetch(cli, http, a.project, id) {
                Ok(f) if f.has_text => {
                    texts.insert(id.to_string(), f.trace);
                    Look::Readable {
                        failed_verdict: f.failed_verdict,
                    }
                }
                Ok(_) => {
                    no_text += 1;
                    Look::Nothing
                }
                Err(e) => {
                    eprintln!("  ! trace {} skipped: {e:#}", crate::util::short(id));
                    unreadable += 1;
                    Look::Nothing
                }
            }
        })
    };
    let ids = match picks {
        Some(ids) => {
            println!(
                "resuming: {} trace(s) chosen by the unfinished run",
                ids.len()
            );
            ids.iter().for_each(|id| {
                look(id);
            });
            ids.to_vec()
        }
        None => {
            let limit = a.max_traces.saturating_mul(WINDOW_PER_TRACE);
            let window: Vec<Candidate> = source::settled(cli, http, a.project, limit)?
                .into_iter()
                .map(|t| Candidate {
                    error: t.status == "error",
                    trace_id: t.trace_id,
                })
                .collect();
            let c = choose(&window, a.max_traces, a.random_share, look);
            println!(
                "chose {} trace(s) of the newest {} settled: {} at random, {} that errored or \
                 failed a verdict",
                c.trace_ids.len(),
                window.len(),
                c.random,
                c.failing
            );
            c.trace_ids
        }
    };
    if no_text + unreadable > 0 {
        println!("{no_text} trace(s) had no text to read, {unreadable} could not be fetched");
    }
    let traces = ids.iter().filter_map(|id| texts.remove(id)).collect();
    Ok((traces, picks.is_some()))
}

fn send(
    cli: &Cli,
    http: &reqwest::blocking::Client,
    draft: &FailureTaxonomy,
) -> Result<FailureTaxonomy> {
    let mut body = serde_json::to_value(draft)?;
    if let Some(o) = body.as_object_mut() {
        // The server assigns these.
        for k in ["id", "version", "created_at"] {
            o.remove(k);
        }
    }
    let stored: Value = post(cli, http, "/v1/failure-taxonomies", &body)?;
    serde_json::from_value(stored).context("decoding the stored draft")
}

fn report(r: &Reading, chosen: usize, saturate_after: usize) {
    println!(
        "read {} of {chosen} trace(s), {} went wrong, {} failure mode(s); the last new one came \
         from trace {}",
        r.traces_read,
        r.went_wrong,
        r.modes.len(),
        r.last_new_mode_at.map_or("-".into(), |n| n.to_string()),
    );
    if r.saturated {
        println!("stopped: the last {} trace(s) added no new mode", r.quiet);
    } else {
        println!(
            "not saturated: only the last {} trace(s) added no new mode, short of {saturate_after}. \
             A larger --max-traces may find more",
            r.quiet
        );
    }
    if !r.failed.is_empty() {
        println!(
            "{} trace(s) got no usable note: {}",
            r.failed.len(),
            r.failed.join(", ")
        );
    }
    let d = r.dropped;
    if d.invented_notes + d.unsupported_modes + d.unplaced_notes > 0 {
        println!(
            "dropped from the model's answers: {} citation(s) of traces it was not shown, {} \
             mode(s) no trace supports; {} note(s) ended under no mode",
            d.invented_notes, d.unsupported_modes, d.unplaced_notes
        );
    }
    if !r.over_limit.is_empty() {
        println!("left off, the list is full: {}", r.over_limit.join(", "));
    }
    for m in &r.modes {
        println!("  - {}: {}", m.key, m.title);
    }
}

/// What to do with the draft, and what it does not do by itself.
fn next_step(draft: &FailureTaxonomy, existing: &[FailureTaxonomy]) -> String {
    let mut s = format!(
        "draft '{}' v{} stored as {}. Read it (`lt failures show {}`), then freeze it to tag \
         traces with it (`lt failures freeze {}`)",
        draft.name, draft.version, draft.id, draft.id, draft.id
    );
    let frozen = existing
        .iter()
        .filter(|t| t.name == draft.name && t.status == TaxonomyStatus::Frozen)
        .max_by_key(|t| t.version);
    if let Some(f) = frozen {
        s.push_str(&format!(
            ". Frozen v{} is unchanged and stays in use until then",
            f.version
        ));
    }
    s
}
