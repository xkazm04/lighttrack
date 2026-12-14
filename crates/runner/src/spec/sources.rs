//! Event-sourced cases: fetching the input a case names by event id (track residue).
//!
//! A mined case is written into a repository as `source: { event, sha256 }` and no text, because
//! the text is production traffic and the repository may be public. The input is fetched here,
//! from the server the run talks to, immediately before the spec is upserted — and hashed, so the
//! case that runs is the one somebody reviewed.
//!
//! A case that cannot be fetched is **not run and not hidden**: it is dropped from this run's case
//! list, counted `unresolved`, and the run is `partial`, which a gate reads as unverified (exit
//! 4). That is the expected result in a CI job whose server was started empty a minute ago: a
//! mined spec is only verified against a server that holds the events it names.

use serde_json::{json, Value};

use lighttrack_core::replay_fold::sha256_hex;

use super::ResolvedSpec;
use crate::cli::Cli;
use crate::http::get;

/// The run-report key counting the cases a spec named and this run could not fetch.
pub(crate) const UNRESOLVED_KEY: &str = "unresolved";

/// One case that did not run, and why.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Unresolved {
    /// 1-based position in the spec's case list as written.
    pub(crate) case: usize,
    pub(crate) id: Option<String>,
    pub(crate) event: String,
    pub(crate) why: String,
}

impl Unresolved {
    pub(crate) fn name(&self) -> String {
        match &self.id {
            Some(id) => format!("case {} ('{id}')", self.case),
            None => format!("case {}", self.case),
        }
    }
}

/// The text a case built from an event's stored input runs on: a bare string as it is, the single
/// user turn of a chat-shaped input, and otherwise the stored value as JSON text. One function,
/// because the hash a proposal writes and the hash a run checks must be of the same bytes.
pub(crate) fn case_input(input: &Value) -> Option<String> {
    if input.is_null() {
        return None;
    }
    let text = crate::replay_traffic::user_text(input)
        .unwrap_or_else(|| crate::util::value_to_text(input));
    (!text.trim().is_empty()).then_some(text)
}

pub(crate) fn sha256_text(text: &str) -> String {
    sha256_hex(text.as_bytes())
}

/// Fill every event-sourced case's input from the server. Cases that cannot be filled are removed
/// from `spec.cases` and returned; `spec.sources` is empty afterwards.
pub(crate) fn resolve(
    cli: &Cli,
    http: &reqwest::blocking::Client,
    spec: &mut ResolvedSpec,
) -> Vec<Unresolved> {
    let mut failed: Vec<Unresolved> = Vec::new();
    for s in std::mem::take(&mut spec.sources) {
        let fetched: Result<Value, String> =
            get::<Value>(cli, http, &format!("/v1/events/{}", s.event)).map_err(|e| {
                // The server's own sentence is not repeated: "no such event here" is the whole fact.
                match e.to_string() {
                    m if m.contains("HTTP 404") => "this server has no such event".to_string(),
                    m => format!("the event could not be read ({})", first_line(&m)),
                }
            });
        let outcome = fetched.and_then(|ev| match case_input(&ev["input"]) {
            None => Err("the event has no input".to_string()),
            Some(text) if sha256_text(&text) != s.sha256 => Err(
                "the event's input does not hash to the case's sha256: it is not the input \
                 the case was written for"
                    .to_string(),
            ),
            Some(text) => Ok(text),
        });
        match outcome {
            Ok(text) => spec.cases[s.case].input = text,
            Err(why) => failed.push(Unresolved {
                case: s.case + 1,
                id: spec.cases[s.case].id.clone(),
                event: s.event,
                why,
            }),
        }
    }
    // Highest position first, so each removal leaves the positions still to remove where they were.
    let mut drop: Vec<usize> = failed.iter().map(|u| u.case - 1).collect();
    drop.sort_unstable_by(|a, b| b.cmp(a));
    for i in drop {
        spec.cases.remove(i);
    }
    failed
}

fn first_line(m: &str) -> String {
    m.lines().next().unwrap_or("").chars().take(120).collect()
}

/// What rides on every run report of a spec with unresolved cases: the count, and `partial`, so
/// such a run is never taken for a baseline or read as a finished whole.
pub(crate) fn unresolved_extra(n: usize) -> Option<Value> {
    (n > 0).then(|| json!({ UNRESOLVED_KEY: n, "partial": true }))
}

/// Whether a run carrying `extra` must end `partial` whatever its cases scored: it did not run the
/// whole spec. A run that was stopped keeps saying so.
pub(crate) fn holds_partial(extra: Option<&Value>, status: &str) -> bool {
    let n = extra
        .and_then(|e| e.get(UNRESOLVED_KEY))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    // A targeted re-run (`--cases`) is the other run that never ran whole (`crate::case_subset`).
    // Asked for counts as much as resolved: the caller holds the request, the modes the stamp.
    let targeted = extra.is_some_and(|e| {
        lighttrack_core::is_targeted_run(e) || e.get(crate::case_subset::REQUESTED_KEY).is_some()
    });
    (n > 0 || targeted) && !matches!(status, "cancelled" | "aborted")
}
