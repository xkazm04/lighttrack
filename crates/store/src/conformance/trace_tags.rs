//! `Surface::FailureModes`: trace screens, trace annotations and the rows the summary counts (M34).
//!
//! What is pinned here:
//!
//! 1. **Writing the same look again replaces it** and keeps its id; another digest, screener or
//!    taxonomy is another row.
//! 2. **A batch lands whole.**
//! 3. **`tagged_traces` counts a trace once**, by its newest annotation, dated by when the trace
//!    happened, and says `random` only for a trace the random slice admitted.

use lighttrack_core::time::{Duration, Timestamp};
use lighttrack_core::{new_id, AdmittedBy, ModeHit, TraceAnnotation, TraceScreen, RULES_SCREENER};

use super::failure_modes::sample_taxonomy;
use super::fixtures::sample_event;
use super::refusals::refused;
use crate::{Result, Scope, Store, TraceAnnotationFilter, TraceScreenFilter};

fn screen(project: &str, trace: &str, digest: &str, by: Option<AdmittedBy>) -> TraceScreen {
    TraceScreen {
        id: new_id(),
        project_id: project.to_string(),
        trace_id: trace.to_string(),
        screener: RULES_SCREENER.to_string(),
        suspicion: 0.25,
        signals: vec!["error_span".to_string(), "retry".to_string()],
        evidence_digest: digest.to_string(),
        admitted_by: by,
        cost_usd: Some(0.0004),
        created_at: Timestamp::now(),
    }
}

fn tag(project: &str, taxonomy: &str, trace: &str, digest: &str, keys: &[&str]) -> TraceAnnotation {
    TraceAnnotation {
        id: new_id(),
        project_id: project.to_string(),
        trace_id: trace.to_string(),
        taxonomy_id: taxonomy.to_string(),
        modes: keys
            .iter()
            .map(|k| ModeHit {
                key: (*k).to_string(),
                score: 0.75,
                evidence_span_id: Some("span-1".to_string()),
            })
            .collect(),
        none_fit: false,
        annotator: "model:conformance".to_string(),
        evidence_digest: digest.to_string(),
        cost_usd: None,
        created_at: Timestamp::now(),
    }
}

pub(super) fn trace_tags(store: &dyn Store) -> Result<()> {
    screens(store)?;
    annotations(store)?;
    tagged(store)
}

fn screens(store: &dyn Store) -> Result<()> {
    let pid = new_id();
    let in_project = TraceScreenFilter {
        project: Some(pid.clone()),
        ..Default::default()
    };
    let now = Timestamp::now();
    let mut first = screen(&pid, "tr-1", "d1", None);
    first.created_at = now - Duration::hours(3);
    let mut other_digest = screen(&pid, "tr-1", "d2", Some(AdmittedBy::Suspicion));
    other_digest.created_at = now - Duration::hours(2);
    let mut other_screener = screen(&pid, "tr-1", "d1", Some(AdmittedBy::Random));
    other_screener.screener = "model:haiku/1".to_string();
    other_screener.created_at = now - Duration::hours(1);
    let batch = [first.clone(), other_digest.clone(), other_screener.clone()];
    let ids = store.upsert_trace_screens(&batch)?;
    assert_eq!(ids, batch.clone().map(|s| s.id), "fresh rows keep their id");

    let got = store.list_trace_screens(&in_project)?;
    assert_eq!(
        got.iter().map(|s| s.id.clone()).collect::<Vec<_>>(),
        vec![ids[2].clone(), ids[1].clone(), ids[0].clone()],
        "newest first"
    );
    assert_eq!(got[2].signals, first.signals);
    assert_eq!((got[2].suspicion, got[2].cost_usd), (0.25, Some(0.0004)));
    assert_eq!(got[2].admitted_by, None, "absent stays absent");

    // The same look again: replaced, under the id it was first stored with.
    let mut again = screen(&pid, "tr-1", "d1", Some(AdmittedBy::Error));
    again.suspicion = 0.9;
    assert_eq!(
        store.upsert_trace_screens(std::slice::from_ref(&again))?,
        vec![first.id.clone()]
    );
    let got = store.list_trace_screens(&in_project)?;
    assert_eq!(got.len(), 3, "a replacement adds no row");
    assert_eq!(got[0].id, first.id, "and is the newest write");
    assert_eq!(
        (got[0].suspicion, got[0].admitted_by),
        (0.9, Some(AdmittedBy::Error))
    );

    let narrowed = |f: TraceScreenFilter| -> Result<usize> {
        Ok(store
            .list_trace_screens(&TraceScreenFilter {
                project: Some(pid.clone()),
                ..f
            })?
            .len())
    };
    let by_screener = TraceScreenFilter {
        screener: Some(RULES_SCREENER.to_string()),
        ..Default::default()
    };
    assert_eq!(narrowed(by_screener)?, 2);
    let by_admission = TraceScreenFilter {
        admitted_by: Some(AdmittedBy::Random),
        ..Default::default()
    };
    assert_eq!(narrowed(by_admission)?, 1);
    let by_trace = TraceScreenFilter {
        trace_id: Some("tr-2".to_string()),
        ..Default::default()
    };
    assert_eq!(narrowed(by_trace)?, 0);
    let stranger = TraceScreenFilter {
        project: Some(new_id()),
        ..Default::default()
    };
    assert!(store.list_trace_screens(&stranger)?.is_empty());
    assert_eq!(store.upsert_trace_screens(&[])?, Vec::<String>::new());
    Ok(())
}

fn annotations(store: &dyn Store) -> Result<()> {
    let pid = new_id();
    let now = Timestamp::now();
    let mut batch = [
        tag(&pid, "tax-a", "tr-1", "d1", &["wrong-tool", "gave-up"]),
        tag(&pid, "tax-a", "tr-2", "d1", &["wrong-tool-call"]),
        tag(&pid, "tax-b", "tr-1", "d1", &["wrong-tool"]),
    ];
    for (i, a) in batch.iter_mut().enumerate() {
        a.created_at = now - Duration::hours(3 - i as i64);
    }
    let ids = store.upsert_trace_annotations(&batch)?;
    let list = |f: TraceAnnotationFilter| {
        store.list_trace_annotations(&TraceAnnotationFilter {
            project: Some(pid.clone()),
            ..f
        })
    };
    let under_a = TraceAnnotationFilter {
        taxonomy_id: Some("tax-a".to_string()),
        ..Default::default()
    };
    let got = list(under_a.clone())?;
    assert_eq!(got.len(), 2);
    assert_eq!(got[1].modes, batch[0].modes, "the hits round-trip whole");

    let tagged = list(TraceAnnotationFilter {
        mode: Some("wrong-tool".to_string()),
        ..under_a.clone()
    })?;
    assert_eq!(
        tagged.iter().map(|a| a.id.as_str()).collect::<Vec<_>>(),
        vec![ids[0].as_str()],
        "a mode is matched whole, never as a prefix of another key"
    );

    let page = |cursor| TraceAnnotationFilter {
        limit: 2,
        cursor,
        ..Default::default()
    };
    let first = list(page(None))?;
    let last = &first[1];
    let cursor =
        crate::codec::encode_event_cursor(&crate::codec::fmt_ts(last.created_at), &last.id);
    let second = list(page(Some(cursor)))?;
    assert_eq!(
        first
            .iter()
            .chain(&second)
            .map(|a| a.id.clone())
            .collect::<Vec<_>>(),
        vec![ids[2].clone(), ids[1].clone(), ids[0].clone()],
        "two pages are the whole ledger, with no repeat"
    );

    let mut again = tag(&pid, "tax-a", "tr-1", "d1", &[]);
    again.none_fit = true;
    assert_eq!(
        store.upsert_trace_annotations(&[again])?,
        vec![ids[0].clone()]
    );
    let got = list(under_a)?;
    assert_eq!(got.len(), 2, "a replacement adds no row");
    assert!(got[0].modes.is_empty() && got[0].none_fit);
    Ok(())
}

fn tagged(store: &dyn Store) -> Result<()> {
    let (pid, stranger) = (new_id(), new_id());
    let now = Timestamp::now();
    let happened = now - Duration::days(9);
    for (project, days) in [(&pid, 9), (&pid, 8), (&stranger, 30)] {
        let mut ev = sample_event(project, "m", 1, 1, 0.0);
        ev.trace_id = Some("tr-old".to_string());
        ev.ts = now - Duration::days(days);
        store.insert_event(&ev)?;
    }

    // Read twice: the later digest is the one that counts.
    let mut stale = tag(&pid, "tax", "tr-old", "d1", &["wrong-tool"]);
    stale.created_at = now - Duration::hours(2);
    let mut newest = tag(&pid, "tax", "tr-old", "d2", &["gave-up"]);
    newest.created_at = now - Duration::hours(1);
    let eventless = tag(&pid, "tax", "tr-gone", "d1", &[]);
    store.upsert_trace_annotations(&[
        stale,
        newest,
        eventless.clone(),
        tag(&pid, "other", "tr-elsewhere", "d1", &["wrong-tool"]),
        tag(&stranger, "tax", "tr-theirs", "d1", &["wrong-tool"]),
    ])?;
    store.upsert_trace_screens(&[
        screen(&pid, "tr-old", "d1", Some(AdmittedBy::Random)),
        screen(&pid, "tr-old", "d2", Some(AdmittedBy::Suspicion)),
        screen(&pid, "tr-gone", "d1", Some(AdmittedBy::Suspicion)),
        screen(&pid, "tr-untagged", "d1", Some(AdmittedBy::Random)),
        // Another project's random slice says nothing about this one's trace of the same id.
        screen(&stranger, "tr-gone", "d1", Some(AdmittedBy::Random)),
    ])?;

    let mut got = store.tagged_traces(&pid, "tax")?;
    got.traces.sort_by(|a, b| a.trace_id.cmp(&b.trace_id));
    let ids: Vec<&str> = got.traces.iter().map(|t| t.trace_id.as_str()).collect();
    assert_eq!(ids, vec!["tr-gone", "tr-old"], "one row per trace");
    let (gone, old) = (&got.traces[0], &got.traces[1]);
    assert_eq!(old.modes[0].key, "gave-up", "the newest annotation counts");
    assert_eq!(
        old.seen_at.timestamp_nanos_opt(),
        happened.timestamp_nanos_opt(),
        "dated by the trace's own first event, in its own project"
    );
    assert!(old.random, "in the random slice, whatever else admitted it");
    assert!(!gone.random);
    assert_eq!(
        gone.seen_at.timestamp_nanos_opt(),
        eventless.created_at.timestamp_nanos_opt(),
        "a trace whose events are gone is dated by its annotation"
    );
    assert_eq!(got.random_admitted, 2, "tagged or not");
    assert!(store.tagged_traces(&pid, "nothing")?.traces.is_empty());
    Ok(())
}

/// A backend without the surface refuses every method. An empty listing would read as "no trace
/// shows any failure mode".
pub(super) fn refusals(store: &dyn Store) -> Vec<&'static str> {
    let pid = new_id();
    let scope = Scope::Project(&pid);
    let t = sample_taxonomy(&pid, "probe", 1);
    refused("insert_failure_taxonomy", store.insert_failure_taxonomy(&t));
    refused("update_failure_taxonomy", store.update_failure_taxonomy(&t));
    refused(
        "freeze_failure_taxonomy",
        store.freeze_failure_taxonomy(scope, &t.id, Timestamp::now(), "k"),
    );
    refused(
        "get_failure_taxonomy",
        store.get_failure_taxonomy(scope, &t.id),
    );
    refused(
        "list_failure_taxonomies",
        store.list_failure_taxonomies(scope, None),
    );
    refused(
        "upsert_trace_screens",
        store.upsert_trace_screens(&[screen(&pid, "tr", "d", None)]),
    );
    refused(
        "list_trace_screens",
        store.list_trace_screens(&TraceScreenFilter::default()),
    );
    refused(
        "upsert_trace_annotations",
        store.upsert_trace_annotations(&[tag(&pid, &t.id, "tr", "d", &[])]),
    );
    refused(
        "list_trace_annotations",
        store.list_trace_annotations(&TraceAnnotationFilter::default()),
    );
    refused("tagged_traces", store.tagged_traces(&pid, &t.id));
    vec![
        "insert_failure_taxonomy",
        "update_failure_taxonomy",
        "freeze_failure_taxonomy",
        "get_failure_taxonomy",
        "list_failure_taxonomies",
        "upsert_trace_screens",
        "list_trace_screens",
        "upsert_trace_annotations",
        "list_trace_annotations",
        "tagged_traces",
    ]
}
