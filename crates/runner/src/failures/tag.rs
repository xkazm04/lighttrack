//! `failures tag`: mark which modes of one frozen list each trace shows.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use anyhow::{bail, Context, Result};
use lighttrack_core::{FailureTaxonomy, TraceAnnotation};
use lighttrack_engine::EngineConfig;

use super::annotate::{self, Tagged};
use super::ask::{Answer, AskError, Asker, Question, GIVE_UP_AFTER};
use super::saved::Saved;
use super::source::{self, TraceText};
use super::tag_store::{already_out, already_stored, append, send, Seen};
use super::{prompts, taxonomy};
use crate::cli::Cli;
use crate::util::{parallel_map, short};

/// Settled traces looked through for untagged ones, per trace the run may tag.
const WINDOW_PER_TRACE: usize = 10;
/// Most annotations one write may carry; the API refuses more.
const MAX_WRITE: usize = 500;

pub(crate) struct TagArgs<'a> {
    pub(crate) project: &'a str,
    pub(crate) taxonomy: Option<&'a str>,
    pub(crate) model: &'a str,
    pub(crate) limit: usize,
    /// `(traces, list, out)`: the run that needs no API.
    pub(crate) files: Option<(&'a str, &'a str, &'a str)>,
    pub(crate) plan: bool,
}

#[derive(Debug, Default, PartialEq)]
pub(crate) struct TagStats {
    pub(crate) tagged: usize,
    pub(crate) with_modes: usize,
    pub(crate) none_fit: usize,
    pub(crate) clean: usize,
    /// No usable answer. Not tagged, and never counted as clean.
    pub(crate) failed: Vec<String>,
    pub(crate) unknown_keys: usize,
    pub(crate) per_mode: BTreeMap<String, usize>,
}

pub(crate) fn run(
    cli: &Cli,
    http: &reqwest::blocking::Client,
    engine: &EngineConfig,
    state: &Path,
    a: &TagArgs,
) -> Result<TagStats> {
    let list = match a.files {
        Some((_, list, _)) => taxonomy::from_file(list)?,
        None => taxonomy::resolve(cli, http, a.project, a.taxonomy)?,
    };
    println!(
        "tagging with '{}' v{} ({}), {} mode(s)",
        list.name,
        list.version,
        list.id,
        list.modes.len()
    );
    let traces = match a.files {
        Some((traces, _, out)) => untagged_in_file(traces, a.limit, &already_out(out, &list.id)?)?,
        None => untagged_in_api(cli, http, a, &list)?,
    };
    if traces.is_empty() {
        println!("nothing to tag");
        return Ok(TagStats::default());
    }
    let saved = Saved::load(state, &format!("tag-{}-{}", a.project, list.id))?;
    let prices = super::prices(cli, http, a.files.is_some());
    let asker = Asker::new(engine, a.model, prices, cli.max_cost, saved);
    let questions: Vec<Question> = traces
        .iter()
        .map(|t| prompts::tag(&list.modes, &t.trace_id, &t.text))
        .collect();
    if !super::cleared(&asker, &questions, "", a.plan)? {
        return Ok(TagStats::default());
    }
    asker.saved.open()?;
    let deliver = |rows: &[TraceAnnotation]| match a.files {
        Some((_, _, out)) => append(out, rows),
        None => send(cli, http, rows),
    };
    let mut stats = TagStats::default();
    let ran = tag_all(
        &asker, &list, a.project, &traces, &questions, cli.jobs, &deliver, &mut stats,
    );
    println!("{}", stats.summary());
    println!("{}", asker.spend_line());
    ran?;
    if stats.tagged == 0 {
        bail!("no trace was tagged; see the lines above for each cause");
    }
    Ok(stats)
}

#[allow(clippy::too_many_arguments)]
fn tag_all(
    asker: &Asker,
    list: &FailureTaxonomy,
    project: &str,
    traces: &[TraceText],
    questions: &[Question],
    jobs: usize,
    deliver: &dyn Fn(&[TraceAnnotation]) -> Result<()>,
    stats: &mut TagStats,
) -> Result<()> {
    let keys: BTreeSet<&str> = list.modes.iter().map(|m| m.key.as_str()).collect();
    // Delivered chunk by chunk, so a run that stops has stored all but its last few answers, and
    // those are on disk.
    let chunk = (jobs.max(1) * 4).min(MAX_WRITE);
    let mut failed_in_a_row = 0;
    for (batch, asked) in traces.chunks(chunk).zip(questions.chunks(chunk)) {
        let answers = parallel_map(batch.len(), jobs, |i| {
            asker.ask(&asked[i], |v| annotate::parse(v, &keys))
        });
        let mut rows = Vec::new();
        let (mut halted, mut fatal) = (false, None);
        for (t, answer) in batch.iter().zip(answers) {
            match answer {
                Ok(ans) => {
                    failed_in_a_row = 0;
                    stats.unknown_keys += ans.value.unknown_keys;
                    rows.push(annotation(project, list, t, ans, asker.spec()));
                }
                Err(AskError::Halted) => halted = true,
                Err(AskError::Failed { why, fatal: f }) => {
                    eprintln!("  ! trace {} not tagged: {why}", short(&t.trace_id));
                    stats.failed.push(t.trace_id.clone());
                    failed_in_a_row += 1;
                    if f || failed_in_a_row >= GIVE_UP_AFTER {
                        fatal = Some(why);
                    }
                }
            }
        }
        if !rows.is_empty() {
            deliver(&rows).context(
                "the finished tags could not be stored; they are saved, so the same command \
                 stores them without asking the model again",
            )?;
            rows.iter().for_each(|r| stats.count(r));
        }
        if let Some(why) = fatal {
            bail!("stopped, the calls keep failing: {why}. Finished answers are kept");
        }
        if halted {
            bail!(asker.halted_message());
        }
    }
    Ok(())
}

fn annotation(
    project: &str,
    list: &FailureTaxonomy,
    t: &TraceText,
    a: Answer<Tagged>,
    annotator: &str,
) -> TraceAnnotation {
    TraceAnnotation {
        id: String::new(),
        project_id: project.to_string(),
        trace_id: t.trace_id.clone(),
        taxonomy_id: list.id.clone(),
        modes: a.value.mode_hits(&t.step_spans),
        none_fit: a.value.none_fit,
        annotator: annotator.to_string(),
        evidence_digest: t.digest.clone(),
        cost_usd: a.cost_usd,
        created_at: lighttrack_core::time::Timestamp::now(),
    }
}

/// The newest settled traces this list has not tagged as they now read.
fn untagged_in_api(
    cli: &Cli,
    http: &reqwest::blocking::Client,
    a: &TagArgs,
    list: &FailureTaxonomy,
) -> Result<Vec<TraceText>> {
    let done = already_stored(cli, http, a.project, &list.id)?;
    let window = source::settled(
        cli,
        http,
        a.project,
        a.limit.saturating_mul(WINDOW_PER_TRACE),
    )?;
    let (mut out, mut tagged, mut no_text, mut unreadable) = (Vec::new(), 0, 0, 0);
    for t in &window {
        if out.len() >= a.limit {
            break;
        }
        match source::fetch(cli, http, a.project, &t.trace_id) {
            Ok(f) if !f.has_text => no_text += 1,
            Ok(f) if done.contains(&(f.trace.trace_id.clone(), f.trace.digest.clone())) => {
                tagged += 1;
            }
            Ok(f) => out.push(f.trace),
            Err(e) => {
                eprintln!("  ! trace {} skipped: {e:#}", short(&t.trace_id));
                unreadable += 1;
            }
        }
    }
    println!(
        "{} trace(s) to tag; {tagged} already tagged, {no_text} had no text to read, {unreadable} \
         could not be fetched",
        out.len()
    );
    Ok(out)
}

fn untagged_in_file(path: &str, limit: usize, done: &Seen) -> Result<Vec<TraceText>> {
    let (traces, empty) = source::from_file(path)?;
    let all = traces.len();
    let mut out: Vec<TraceText> = traces
        .into_iter()
        .filter(|t| !done.contains(&(t.trace_id.clone(), t.digest.clone())))
        .collect();
    println!(
        "{} trace(s) to tag; {} already tagged, {empty} had no text to read",
        out.len().min(limit),
        all - out.len()
    );
    out.truncate(limit);
    Ok(out)
}

impl TagStats {
    /// Count one stored annotation.
    fn count(&mut self, t: &TraceAnnotation) {
        self.tagged += 1;
        if t.none_fit {
            self.none_fit += 1;
        } else if t.modes.is_empty() {
            self.clean += 1;
        } else {
            self.with_modes += 1;
        }
        for h in &t.modes {
            *self.per_mode.entry(h.key.clone()).or_default() += 1;
        }
    }

    fn summary(&self) -> String {
        let mut s = format!(
            "tagged {}: {} show a listed mode, {} failed in a way no mode names, {} show no \
             failure; {} got no usable answer",
            self.tagged,
            self.with_modes,
            self.none_fit,
            self.clean,
            self.failed.len()
        );
        if self.unknown_keys > 0 {
            s.push_str(&format!(
                "; {} mode key(s) not on the list were dropped",
                self.unknown_keys
            ));
        }
        for (k, n) in &self.per_mode {
            s.push_str(&format!("\n  - {k}: {n}"));
        }
        if self.tagged > 0 {
            s.push_str(
                "\nThese count the traces of this run. They are not rates: how common a mode is \
                 can only be read from randomly chosen traces",
            );
        }
        s
    }
}
