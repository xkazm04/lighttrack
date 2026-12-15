//! `Surface::Outcomes`: the outcome ledger (track residue, M32).
//!
//! What is pinned here is what a policy derivation depends on and cannot see for itself:
//!
//! 1. **A duplicate id is a conflict, not a second row and not an overwrite.** A re-delivered
//!    observation that counted twice would move a derived label on nothing but a retry.
//! 2. **A subject filter is kind *and* id.** A trace id and an event id may be the same string
//!    (callers choose both); an outcome on `trace:x` must not be read as one on `event:x`.
//! 3. **The page order is `observed_at`, not arrival.** A policy settles on when a thing happened;
//!    a backfilled outcome that arrived late must sort where it belongs.
//! 4. **The count and the listing agree**, and the count is confined by its scope.

use lighttrack_core::time::{Duration, Timestamp};
use serde_json::json;

use lighttrack_core::{new_id, Outcome, OutcomeFilter, OutcomeSubject};

use crate::{Result, Scope, Store, StoreError};

pub(super) fn sample_outcome(project: &str, subject: OutcomeSubject, signal: &str) -> Outcome {
    let now = Timestamp::now();
    Outcome {
        id: new_id(),
        project_id: project.to_string(),
        subject,
        signal: signal.to_string(),
        value: None,
        actor: None,
        source: "sdk".to_string(),
        observed_at: now,
        created_at: now,
    }
}

fn in_project(pid: &str) -> OutcomeFilter {
    OutcomeFilter {
        project: Some(pid.to_string()),
        ..Default::default()
    }
}

pub(super) fn outcomes(store: &dyn Store, _run_pid: &str) -> Result<()> {
    // A project of its own: the counts below are exact, and the run's shared project may carry
    // outcomes other sections wrote.
    let pid = new_id();
    let shared = new_id();
    let now = Timestamp::now();

    let mut on_event = sample_outcome(
        &pid,
        OutcomeSubject::Event(shared.clone()),
        "labels_applied",
    );
    on_event.value = Some(json!({ "kind": "bug", "sigs": ["node", "scheduling"] }));
    on_event.actor = Some("maintainer".to_string());
    on_event.source = "connector:github-labels".to_string();
    on_event.observed_at = now - Duration::hours(3);
    store.insert_outcome(&on_event)?;

    // The same id string as a TRACE subject, observed later but inserted with an older arrival.
    let mut on_trace = sample_outcome(&pid, OutcomeSubject::Trace(shared.clone()), "thumb");
    on_trace.value = Some(json!("down"));
    on_trace.observed_at = now - Duration::hours(1);
    on_trace.created_at = now - Duration::hours(9);
    store.insert_outcome(&on_trace)?;

    let mut second_thumb = sample_outcome(&pid, OutcomeSubject::Event(new_id()), "thumb");
    second_thumb.observed_at = now - Duration::hours(2);
    store.insert_outcome(&second_thumb)?;

    round_trip(store, &pid, &on_event)?;
    duplicate_is_a_conflict(store, &on_event)?;
    subject_is_kind_and_id(store, &pid, &shared, &on_event, &on_trace)?;
    ordered_and_paged_by_observed_at(store, &pid, [&on_trace, &second_thumb, &on_event])?;
    window_and_signal(store, &pid, now, &on_event)?;
    counts(store, &pid)?;
    Ok(())
}

fn round_trip(store: &dyn Store, pid: &str, sent: &Outcome) -> Result<()> {
    let got = store
        .list_outcomes(&OutcomeFilter {
            subject: Some(sent.subject.clone()),
            ..in_project(pid)
        })?
        .into_iter()
        .find(|o| o.id == sent.id)
        .expect("an inserted outcome must be listed under its own subject");
    assert_eq!(got.subject, sent.subject, "subject");
    assert_eq!(got.signal, "labels_applied");
    assert_eq!(got.value, sent.value, "the reference round-trips whole");
    assert_eq!(got.actor.as_deref(), Some("maintainer"));
    assert_eq!(got.source, "connector:github-labels");
    assert_eq!(
        got.observed_at.timestamp_nanos_opt(),
        sent.observed_at.timestamp_nanos_opt(),
        "observed_at round-trips at full precision"
    );
    Ok(())
}

fn duplicate_is_a_conflict(store: &dyn Store, existing: &Outcome) -> Result<()> {
    let mut again = existing.clone();
    again.signal = "reverted".to_string();
    match store.insert_outcome(&again) {
        Err(StoreError::Conflict(_)) => {}
        other => panic!("a duplicate outcome id must be a Conflict, got {other:?}"),
    }
    let stored = store.list_outcomes(&OutcomeFilter {
        subject: Some(existing.subject.clone()),
        ..in_project(&existing.project_id)
    })?;
    assert_eq!(stored.len(), 1, "the refused write must not add a row");
    assert_eq!(
        stored[0].signal, existing.signal,
        "nor overwrite the one that was there"
    );
    Ok(())
}

fn subject_is_kind_and_id(
    store: &dyn Store,
    pid: &str,
    shared: &str,
    on_event: &Outcome,
    on_trace: &Outcome,
) -> Result<()> {
    for (subject, want, not) in [
        (
            OutcomeSubject::Event(shared.to_string()),
            on_event,
            on_trace,
        ),
        (
            OutcomeSubject::Trace(shared.to_string()),
            on_trace,
            on_event,
        ),
    ] {
        let page = store.list_outcomes(&OutcomeFilter {
            subject: Some(subject.clone()),
            ..in_project(pid)
        })?;
        assert!(
            page.iter().any(|o| o.id == want.id),
            "{subject:?} must list its own outcome"
        );
        assert!(
            !page.iter().any(|o| o.id == not.id),
            "{subject:?} must not list the outcome of the other kind sharing its id"
        );
    }
    Ok(())
}

fn ordered_and_paged_by_observed_at(
    store: &dyn Store,
    pid: &str,
    newest_first: [&Outcome; 3],
) -> Result<()> {
    let all = store.list_outcomes(&in_project(pid))?;
    let ids: Vec<&str> = all.iter().map(|o| o.id.as_str()).collect();
    let want: Vec<&str> = newest_first.iter().map(|o| o.id.as_str()).collect();
    assert_eq!(
        ids, want,
        "newest first by observed_at, whatever order they arrived in"
    );

    // Page two starts exactly after page one's last row.
    let first = store.list_outcomes(&OutcomeFilter {
        limit: 2,
        ..in_project(pid)
    })?;
    assert_eq!(first.len(), 2);
    let last = &first[1];
    let cursor =
        crate::codec::encode_event_cursor(&crate::codec::fmt_ts(last.observed_at), &last.id);
    let second = store.list_outcomes(&OutcomeFilter {
        limit: 2,
        cursor: Some(cursor),
        ..in_project(pid)
    })?;
    assert_eq!(
        second.iter().map(|o| o.id.as_str()).collect::<Vec<_>>(),
        vec![want[2]],
        "the cursor resumes after the last row of the previous page, with no repeat"
    );
    Ok(())
}

fn window_and_signal(store: &dyn Store, pid: &str, now: Timestamp, oldest: &Outcome) -> Result<()> {
    let recent = store.list_outcomes(&OutcomeFilter {
        since: Some(now - Duration::minutes(150)),
        ..in_project(pid)
    })?;
    assert_eq!(recent.len(), 2, "`since` is inclusive on observed_at");
    assert!(!recent.iter().any(|o| o.id == oldest.id));

    let early = store.list_outcomes(&OutcomeFilter {
        until: Some(now - Duration::minutes(150)),
        ..in_project(pid)
    })?;
    assert_eq!(early.len(), 1, "`until` is exclusive on observed_at");
    assert_eq!(early[0].id, oldest.id);

    let thumbs = store.list_outcomes(&OutcomeFilter {
        signal: Some("thumb".to_string()),
        ..in_project(pid)
    })?;
    assert_eq!(thumbs.len(), 2);
    assert!(thumbs.iter().all(|o| o.signal == "thumb"));
    Ok(())
}

fn counts(store: &dyn Store, pid: &str) -> Result<()> {
    let by_signal =
        store.count_outcomes_by_signal(Scope::Project(pid), &OutcomeFilter::default())?;
    let pairs: Vec<(&str, u64)> = by_signal
        .iter()
        .map(|c| (c.signal.as_str(), c.count))
        .collect();
    assert_eq!(
        pairs,
        vec![("thumb", 2), ("labels_applied", 1)],
        "one row per signal, largest first"
    );

    let narrowed = store.count_outcomes_by_signal(
        Scope::Project(pid),
        &OutcomeFilter {
            signal: Some("thumb".to_string()),
            ..Default::default()
        },
    )?;
    assert_eq!(narrowed.len(), 1);
    assert_eq!(narrowed[0].count, 2);

    let stranger = new_id();
    assert!(
        store
            .count_outcomes_by_signal(Scope::Project(&stranger), &OutcomeFilter::default())?
            .is_empty(),
        "a project that owns none of them counts none"
    );
    let operator = store.count_outcomes_by_signal(Scope::Operator, &OutcomeFilter::default())?;
    assert!(
        operator.iter().map(|c| c.count).sum::<u64>() >= 3,
        "the operator scope counts every project's"
    );
    Ok(())
}
