//! `lt-runner spec apply`: edit a spec's case list from a reviewed proposal.
//!
//! The one verb here that writes, and it writes a file in a working tree — the spec, or the
//! `cases_file` it names — never the server. `add` entries are appended, `retire` entries are
//! removed, and everything else in the case list is carried through as it was read, key for key:
//! a case key this build does not know (another track's `holdout`, for one) is neither dropped
//! nor rewritten, and a case that carries `holdout` is never removed.
//!
//! An added case is written **without its text** — `source: { event, sha256 }` — unless
//! `--inline` asks for it, and then the text goes through `lighttrack_anon::scrub` first.
//!
//! Applying changes what the spec measures, so its digest changes: the next gated run has no
//! baseline and exits 4. That is the point, not a side effect — removing a case must never turn
//! a red gate green against a baseline that still counted it.

use std::collections::{BTreeMap, BTreeSet};

use anyhow::{bail, Context, Result};
use serde_json::{json, Value};

use lighttrack_core::canonical_json;

use super::apply_file;
use super::propose::{Proposal, SCHEMA};
use crate::cli::Cli;
use crate::http::get;

/// A case key this tool never edits and never removes a case for. Owned by another track.
const HOLDOUT: &str = "holdout";

pub(crate) struct ApplyArgs<'a> {
    pub(crate) proposal: &'a str,
    pub(crate) spec: &'a str,
    pub(crate) inline: bool,
}

/// What an apply will do to a case list, decided before anything is written.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct Plan {
    /// 0-based positions to remove from the list as it stands.
    pub(crate) remove: BTreeSet<usize>,
    /// Cases to append, each as ordered `(key, value)` pairs.
    pub(crate) add: Vec<Vec<(String, Value)>>,
    /// What the proposal asked for and this apply did not do, one sentence each.
    pub(crate) skipped: Vec<String>,
}

/// Decide the edit. `inline` maps an `add` entry's id to its scrubbed input, for `--inline`.
pub(crate) fn plan(
    existing: &[Value],
    proposal: &Proposal,
    inline: Option<&BTreeMap<String, String>>,
) -> Plan {
    let mut out = Plan::default();
    let id_of = |c: &Value| c.get("id").and_then(Value::as_str).map(str::to_string);
    let positional = existing.len() == proposal.stats.cases as usize;
    for r in &proposal.retire {
        let at = match &r.id {
            Some(id) => existing.iter().position(|c| id_of(c).as_ref() == Some(id)),
            None if positional => (r.case as usize).checked_sub(1),
            None => {
                out.skipped.push(format!(
                    "retire case {}: the spec has {} case(s) and the proposal was folded over {}, \
                     so a position no longer names the same case (give the cases ids)",
                    r.case,
                    existing.len(),
                    proposal.stats.cases
                ));
                continue;
            }
        };
        match at.and_then(|i| existing.get(i).map(|c| (i, c))) {
            None => out.skipped.push(format!(
                "retire case {}{}: no such case in the spec",
                r.case,
                r.id.as_ref()
                    .map(|i| format!(" ('{i}')"))
                    .unwrap_or_default()
            )),
            Some((_, c)) if c.get(HOLDOUT).is_some() => out.skipped.push(format!(
                "retire case {}: it carries `{HOLDOUT}`, which this tool never edits",
                r.case
            )),
            Some((i, _)) => {
                out.remove.insert(i);
            }
        }
    }
    let event_of = |c: &Value| c["source"]["event"].as_str().map(str::to_string);
    let mut ids: BTreeSet<String> = existing.iter().filter_map(id_of).collect();
    let events: BTreeSet<String> = existing.iter().filter_map(event_of).collect();
    for e in &proposal.add {
        if ids.contains(&e.id) || events.contains(&e.source.event) {
            out.skipped
                .push(format!("add '{}': the spec already has this case", e.id));
            continue;
        }
        let mut case: Vec<(String, Value)> = vec![("id".into(), json!(e.id))];
        if let Some(texts) = inline {
            match texts.get(&e.id) {
                Some(t) => case.push(("input".into(), json!(t))),
                None => {
                    out.skipped.push(format!(
                        "add '{}': --inline could not read event {} with the proposal's sha256",
                        e.id, e.source.event
                    ));
                    continue;
                }
            }
        }
        match &e.expected {
            // A spec's `expected` is text; a structured reference is written as its canonical JSON.
            Some(Value::String(s)) => case.push(("expected".into(), json!(s))),
            Some(v) => case.push(("expected".into(), json!(canonical_json(v)))),
            None => {}
        }
        case.push(("source".into(), json!(e.source)));
        if let Some(t) = e.tier {
            case.push(("tier".into(), json!(t)));
        }
        case.push((
            "mined".into(),
            json!({ "signal": e.mined.signal, "at": e.mined.at }),
        ));
        ids.insert(e.id.clone());
        out.add.push(case);
    }
    out
}

pub(crate) fn read_proposal(path: &str) -> Result<Proposal> {
    let text = std::fs::read_to_string(path).with_context(|| format!("reading proposal {path}"))?;
    let raw: Value =
        serde_json::from_str(&text).with_context(|| format!("{path} is not valid JSON"))?;
    if raw["schema"] != json!(SCHEMA) {
        bail!("{path} is not a {SCHEMA} file (schema: {})", raw["schema"]);
    }
    serde_json::from_value(raw).with_context(|| format!("decoding proposal {path}"))
}

/// Each `add` entry's input, fetched, checked against the proposal's hash and scrubbed.
fn inline_texts(
    cli: &Cli,
    http: &reqwest::blocking::Client,
    proposal: &Proposal,
) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for e in &proposal.add {
        let Ok(ev) = get::<Value>(cli, http, &format!("/v1/events/{}", e.source.event)) else {
            continue;
        };
        let Some(text) = crate::spec::case_input(&ev["input"]) else {
            continue;
        };
        if crate::spec::sha256_text(&text) == e.source.sha256 {
            out.insert(e.id.clone(), lighttrack_anon::scrub(&text).text);
        }
    }
    out
}

pub(crate) fn apply(cli: &Cli, http: &reqwest::blocking::Client, args: &ApplyArgs) -> Result<()> {
    let proposal = read_proposal(args.proposal)?;
    // The spec must be one this build reads before it is edited: an edit to a file that already
    // did not parse would be blamed for it.
    crate::spec::load(args.spec)?;
    let home = apply_file::open(args.spec)?;
    let texts = args.inline.then(|| inline_texts(cli, http, &proposal));
    let plan = plan(&home.cases, &proposal, texts.as_ref());
    for s in &plan.skipped {
        eprintln!("apply: skipped - {s}");
    }
    if plan.add.is_empty() && plan.remove.is_empty() {
        println!("apply: nothing to change in {}", args.spec);
        return Ok(());
    }
    let (path, text, cases) = apply_file::render(&home, &plan)?;
    crate::spec::check_cases(&cases)
        .context("the edited case list would not parse; nothing written")?;
    std::fs::write(&path, text).with_context(|| format!("writing {}", path.display()))?;
    println!(
        "apply: {} case(s) added, {} retired, {} skipped -> {}",
        plan.add.len(),
        plan.remove.len(),
        plan.skipped.len(),
        path.display()
    );
    if !args.inline && !plan.add.is_empty() {
        println!(
            "apply: the added cases name events and hold no text; they run only against a server \
             that has those events (elsewhere they are counted unresolved and the run is partial)"
        );
    }
    println!(
        "apply: the spec's digest changed, so the next gated run has no baseline and exits 4 \
         until a new baseline is written"
    );
    Ok(())
}
