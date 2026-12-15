//! What one policy version makes of a project's outcomes, right now (track residue, M32).
//!
//! The read both `derive` (which then writes labels) and `GET /v1/outcomes/coverage` (which only
//! counts) are built on, so the number of settled answers a status page shows is the number a
//! derive would write. Blocking: callers run it inside `spawn_db`.
//!
//! Every outcome is accounted for and none is guessed at. A subject that names no stored answer
//! yet is **unresolved**; a trace with more than one successful call is **ambiguous**; an answer
//! whose deciding outcome is younger than the settle window is **pending**. None of them is a
//! pass or a fail until the facts say so.

use std::collections::BTreeMap;

use lighttrack_core::time::Timestamp;

use lighttrack_core::{
    derive, Derivation, LlmEvent, Outcome, OutcomeDecision, OutcomeFilter, OutcomeSubject,
    PolicyRule, SignalMeaning,
};
use lighttrack_store::codec::{encode_event_cursor, fmt_ts};
use lighttrack_store::{EventFilter, Scope, Store, StoreError};

/// Outcome pages of [`OutcomeFilter::MAX_LIMIT`] read at most; beyond it the survey is over the
/// newest outcomes and says so (`truncated`).
const MAX_OUTCOME_PAGES: usize = 50;
/// How many `unusable` reasons are carried back verbatim; the count is always exact.
const MAX_REASONS: usize = 5;

#[derive(Debug, Default)]
pub(crate) struct Survey {
    /// One entry per answer the policy decides today: the event id and the decision.
    pub(crate) decided: Vec<(String, OutcomeDecision)>,
    /// Answers with at least one outcome, resolved to a stored event.
    pub(crate) answers_with_outcomes: u64,
    pub(crate) pending: u64,
    pub(crate) no_signal: u64,
    pub(crate) unusable: u64,
    pub(crate) unusable_reasons: Vec<String>,
    /// Subjects naming an event, or a trace with no successful call, that is not stored (yet).
    pub(crate) unresolved: u64,
    /// Trace subjects with more than one successful call: which answer the outcome is about is
    /// not knowable from the trace id alone.
    pub(crate) ambiguous: u64,
    pub(crate) outcomes: u64,
    pub(crate) truncated: bool,
}

impl Survey {
    pub(crate) fn settled(&self) -> u64 {
        self.decided.len() as u64
    }
    pub(crate) fn passes(&self) -> u64 {
        self.decided.iter().filter(|(_, d)| d.pass).count() as u64
    }
}

pub(crate) fn survey(
    store: &dyn Store,
    project: &str,
    rule: &PolicyRule,
    now: Timestamp,
) -> Result<Survey, StoreError> {
    let mut out = Survey::default();
    let outcomes = all_outcomes(store, project, &mut out)?;

    let mut by_subject: BTreeMap<String, (OutcomeSubject, Vec<Outcome>)> = BTreeMap::new();
    for o in outcomes {
        by_subject
            .entry(o.subject.to_wire())
            .or_insert_with(|| (o.subject.clone(), Vec::new()))
            .1
            .push(o);
    }

    // An event can be named directly and through its trace; both sets of outcomes are about the
    // same answer, so they are merged before the policy reads them.
    let mut by_event: BTreeMap<String, (LlmEvent, Vec<Outcome>)> = BTreeMap::new();
    for (subject, outcomes) in by_subject.into_values() {
        match resolve(store, project, &subject)? {
            Resolved::Event(e) => {
                by_event
                    .entry(e.id.clone())
                    .or_insert_with(|| (*e, Vec::new()))
                    .1
                    .extend(outcomes);
            }
            Resolved::Missing => out.unresolved += 1,
            Resolved::Ambiguous => out.ambiguous += 1,
        }
    }

    out.answers_with_outcomes = by_event.len() as u64;
    for (id, (event, outcomes)) in by_event {
        match derive(rule, event.output.as_ref(), &outcomes, now) {
            Derivation::Decided(d) => out.decided.push((id, d)),
            Derivation::Pending => out.pending += 1,
            Derivation::NoSignal => out.no_signal += 1,
            Derivation::Unusable(why) => {
                out.unusable += 1;
                if out.unusable_reasons.len() < MAX_REASONS {
                    out.unusable_reasons.push(format!("event '{id}': {why}"));
                }
            }
        }
    }
    Ok(out)
}

/// Does the rule read this signal at all? The coverage page prints it beside each count.
pub(crate) fn meaning_str(rule: &PolicyRule, signal: &str) -> &'static str {
    match rule.meaning(signal) {
        SignalMeaning::Pass => "pass",
        SignalMeaning::Fail => "fail",
        SignalMeaning::Reference => "reference",
        SignalMeaning::Ignore => "ignore",
    }
}

fn all_outcomes(
    store: &dyn Store,
    project: &str,
    out: &mut Survey,
) -> Result<Vec<Outcome>, StoreError> {
    let mut f = OutcomeFilter {
        project: Some(project.to_string()),
        limit: OutcomeFilter::MAX_LIMIT,
        ..Default::default()
    };
    let mut all = Vec::new();
    for _ in 0..MAX_OUTCOME_PAGES {
        let page = store.list_outcomes(&f)?;
        let full = page.len() >= OutcomeFilter::MAX_LIMIT;
        f.cursor = page
            .last()
            .map(|o| encode_event_cursor(&fmt_ts(o.observed_at), &o.id));
        all.extend(page);
        if !full {
            out.outcomes = all.len() as u64;
            return Ok(all);
        }
    }
    out.outcomes = all.len() as u64;
    out.truncated = true;
    Ok(all)
}

enum Resolved {
    Event(Box<LlmEvent>),
    Missing,
    Ambiguous,
}

/// The stored answer a subject is about. A trace subject is resolved **here, at read time**, to
/// the trace's one `status = success` event: a gateway caller is handed only the trace id, and the
/// outcome may have been posted before the event was ingested.
fn resolve(
    store: &dyn Store,
    project: &str,
    subject: &OutcomeSubject,
) -> Result<Resolved, StoreError> {
    match subject {
        OutcomeSubject::Event(id) => Ok(match store.get_event(Scope::Project(project), id)? {
            Some(e) => Resolved::Event(Box::new(e)),
            None => Resolved::Missing,
        }),
        OutcomeSubject::Trace(id) => {
            let filter = EventFilter {
                trace_id: Some(id.clone()),
                status: Some("success".to_string()),
                ..Default::default()
            };
            let mut events = store
                .list_events_filtered(Scope::Project(project), &filter, 2)?
                .events;
            Ok(match events.len() {
                0 => Resolved::Missing,
                1 => Resolved::Event(Box::new(events.remove(0))),
                _ => Resolved::Ambiguous,
            })
        }
    }
}
