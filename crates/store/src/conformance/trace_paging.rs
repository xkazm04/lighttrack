//! Trace pages must be keyed on something a late span cannot move.
//!
//! The listing used to page on `(MAX(ts), trace_id)`: a span arriving between two page fetches
//! raised its trace's `MAX(ts)` past the cursor, so that trace jumped ahead of the traversal and was
//! never served. It now pages on `(MIN(received_at), trace_id)`. Also pinned here: the summary
//! discloses how many of its spans were unpriced, and a cursor minted by the old build still decodes.

use lighttrack_core::time::{Duration, Timestamp};

use lighttrack_core::new_id;

use super::fixtures::sample_event;
use crate::{Result, Scope, Store, TraceFilter};

pub(super) fn late_span_does_not_cause_a_skip(store: &dyn Store) -> Result<()> {
    let pid = new_id();
    let now = Timestamp::now();
    let mut ids = Vec::new();
    // Three single-span traces, first seen 10s apart (a, then b, then c: c is newest).
    for (i, name) in ["a", "b", "c"].iter().enumerate() {
        let tid = format!("tp-{name}-{}", new_id());
        let mut e = sample_event(&pid, "m", 1, 1, 0.1);
        e.trace_id = Some(tid.clone());
        e.ts = now - Duration::seconds(60 - i as i64);
        e.received_at = now - Duration::seconds(30 - 10 * i as i64);
        store.insert_event(&e)?;
        ids.push(tid);
    }
    let (a, b, c) = (&ids[0], &ids[1], &ids[2]);

    let page1 = store.list_traces_filtered(Scope::Project(&pid), &TraceFilter::default(), 1)?;
    assert_eq!(&page1.traces[0].trace_id, c, "newest first-seen leads");
    let cursor = page1.next_cursor.expect("two traces remain");

    // A late span lands in the OLDEST trace with a client ts newer than everything: under the old
    // `MAX(ts)` key this lifted `a` ahead of the cursor, so the traversal never served it.
    let mut late = sample_event(&pid, "m", 1, 1, 0.1);
    late.trace_id = Some(a.clone());
    late.cost_usd = None;
    late.ts = now + Duration::seconds(5);
    late.received_at = now;
    store.insert_event(&late)?;

    let mut served = vec![c.clone()];
    let mut next = Some(cursor);
    while let Some(cur) = next {
        let page = store.list_traces_filtered(
            Scope::Project(&pid),
            &TraceFilter {
                cursor: Some(cur),
                ..Default::default()
            },
            1,
        )?;
        served.extend(page.traces.iter().map(|t| t.trace_id.clone()));
        next = page.next_cursor;
    }
    assert_eq!(
        served,
        vec![c.clone(), b.clone(), a.clone()],
        "every trace is served exactly once, in first-seen order, despite the late span"
    );

    let all = store.list_traces_filtered(Scope::Project(&pid), &TraceFilter::default(), 10)?;
    let row = |id: &str| all.traces.iter().find(|t| t.trace_id == id).unwrap();
    assert_eq!(row(a).spans, 2);
    assert_eq!(row(a).unpriced_spans, 1, "the unpriced span is disclosed");
    assert_eq!(row(b).unpriced_spans, 0);

    // A cursor minted by the previous build (bare MAX(ts) position) is still honoured: it may
    // re-serve a trace at the seam but never skips one.
    let old_ts = crate::codec::fmt_ts(now + Duration::seconds(1));
    let old = crate::codec::encode_event_cursor(&old_ts, "zzz");
    let legacy = store.list_traces_filtered(
        Scope::Project(&pid),
        &TraceFilter {
            cursor: Some(old),
            ..Default::default()
        },
        10,
    )?;
    assert_eq!(
        legacy.traces.len(),
        3,
        "a legacy cursor does not skip traces"
    );
    Ok(())
}
