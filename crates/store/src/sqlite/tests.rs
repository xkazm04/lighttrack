use std::collections::BTreeMap;

use lighttrack_core::time::Timestamp;
use serde_json::Value;

use lighttrack_core::{
    new_id, ApiKey, Job, LimitAction, LimitMetric, LimitRule, LimitWindow, LlmEvent, Operation,
    Project, Prompt, PromptVersion, Redaction, Status, Threshold, TokenUsage,
};

use super::SqliteStore;
use crate::Scope;
use crate::{Store, TraceFilter, MAX_TRACE_SPANS};

fn ev(project: &str, model: &str, inp: u64, out: u64, cost: f64) -> LlmEvent {
    LlmEvent {
        id: new_id(),
        project_id: project.into(),
        trace_id: Some("trace-1".into()),
        span_id: None,
        parent_span_id: None,
        ts: Timestamp::now(),
        received_at: Timestamp::now(),
        provider: "anthropic".into(),
        model: model.into(),
        name: None,
        operation: Operation::Chat,
        usage: TokenUsage {
            input: inp,
            output: out,
            cached_input: None,
            reasoning: None,
        },
        cost_usd: Some(cost),
        latency_ms: Some(123),
        status: Status::Success,
        error: None,
        input: None,
        output: None,
        tags: vec!["smoke".into()],
        source: Some("test".into()),
        metadata: serde_json::json!({"k":"v"}),
    }
}

#[test]
fn duplicate_event_id_is_a_conflict_not_an_opaque_error() {
    let s = SqliteStore::open_in_memory().unwrap();
    let mut e = ev("p1", "claude-haiku-4-5", 10, 5, 0.001);
    e.id = "fixed-id".into();
    s.insert_event(&e).unwrap();

    // Re-inserting the same id hits the PK and must surface as a typed `Conflict`, not `Sqlite`/`Other`.
    let err = s.insert_event(&e).unwrap_err();
    assert!(
        matches!(err, crate::StoreError::Conflict(_)),
        "duplicate id should map to Conflict, got {err:?}"
    );
    // The admission path guards the same insert, so a duplicate id through it is a Conflict too.
    let err2 = s.insert_event_checked(&e).unwrap_err();
    assert!(
        matches!(err2, crate::StoreError::Conflict(_)),
        "got {err2:?}"
    );
    // Only the one row exists.
    assert_eq!(s.list_events(Scope::Project("p1"), 10).unwrap().len(), 1);
}

#[test]
fn batch_admission_counts_prior_items_no_cap_bypass() {
    let s = SqliteStore::open_in_memory().unwrap();
    s.create_project(&Project {
        id: "p1".into(),
        name: "p1".into(),
        enabled: true,
        redaction: Redaction::None,
        collective_opt_in: false,
        require_trusted_judge: false,
        archived_at: None,
        created_at: Timestamp::now(),
    })
    .unwrap();
    // Block when usage-with-event reaches 3 (admission breaches on `>=`), so items 1-2 admit.
    s.create_limit_rule(&LimitRule {
        id: new_id(),
        project_id: "p1".into(),
        metric: LimitMetric::Calls,
        window: LimitWindow::Hour,
        threshold: Threshold::Fixed(3.0),
        action: LimitAction::Block,
        enabled: true,
        warn_at: None,
        scope: None,
        escalation: None,
        escalated_until: None,
        origin: None,
        expires_at: None,
    })
    .unwrap();

    // A single batch of 3 must not sail past the cap: items 1-2 admit, item 3 (usage-with-event = 3
    // >= 3, counting the two already-accepted siblings) is rejected and not stored.
    let batch: Vec<LlmEvent> = (0..3)
        .map(|n| {
            let mut e = ev("p1", "m", 1, 1, 0.0);
            e.id = format!("b{n}");
            e
        })
        .collect();
    let outcomes = s.insert_events_checked(&batch);
    assert_eq!(outcomes.len(), 3);
    assert!(outcomes[0].as_ref().unwrap().admitted);
    assert!(outcomes[1].as_ref().unwrap().admitted);
    assert!(
        !outcomes[2].as_ref().unwrap().admitted,
        "3rd item must be capped"
    );
    assert_eq!(
        s.list_events(Scope::Project("p1"), 10).unwrap().len(),
        2,
        "only admitted rows stored"
    );
}

#[test]
fn batch_reports_duplicate_id_as_conflict_without_aborting() {
    let s = SqliteStore::open_in_memory().unwrap();
    let mut a = ev("p1", "m", 1, 1, 0.0);
    a.id = "dup".into();
    let mut b = a.clone(); // same id → conflict
    let mut c = ev("p1", "m", 1, 1, 0.0);
    c.id = "ok".into();
    b.id = "dup".into();
    let outcomes = s.insert_events_checked(&[a, b, c]);
    assert!(outcomes[0].is_ok(), "first insert of the id succeeds");
    assert!(
        matches!(&outcomes[1], Err(crate::StoreError::Conflict(_))),
        "duplicate id in-batch is a per-item Conflict, got {:?}",
        outcomes[1]
    );
    assert!(
        outcomes[2].is_ok(),
        "a later item still processes after a sibling's conflict"
    );
    assert_eq!(s.list_events(Scope::Project("p1"), 10).unwrap().len(), 2);
}

#[test]
fn keyset_pagination_is_stable_across_interleaved_inserts() {
    use lighttrack_core::time::Timestamp;
    let s = SqliteStore::open_in_memory().unwrap();
    // Five events, strictly increasing ts (so DESC order is e5,e4,e3,e2,e1).
    let mk = |n: u32| {
        let mut e = ev("p1", "m", 1, 1, 0.0);
        e.id = format!("e{n}");
        e.ts = Timestamp::with_ymd_and_hms(2026, 1, 1, 0, 0, n).unwrap();
        e
    };
    for n in 1..=5 {
        s.insert_event(&mk(n)).unwrap();
    }

    let filter = crate::EventFilter::default();
    let page1 = s
        .list_events_filtered(Scope::Project("p1"), &filter, 2)
        .unwrap();
    assert_eq!(
        page1
            .events
            .iter()
            .map(|e| e.id.as_str())
            .collect::<Vec<_>>(),
        ["e5", "e4"]
    );
    let c1 = page1.next_cursor.expect("more rows remain");

    // Insert a brand-new, newest event mid-pagination. Keyset paging must not shift the window: the
    // next page continues strictly below e4, unaffected by e6.
    s.insert_event(&mk(6)).unwrap();

    let f2 = crate::EventFilter {
        cursor: Some(c1),
        ..Default::default()
    };
    let page2 = s
        .list_events_filtered(Scope::Project("p1"), &f2, 2)
        .unwrap();
    assert_eq!(
        page2
            .events
            .iter()
            .map(|e| e.id.as_str())
            .collect::<Vec<_>>(),
        ["e3", "e2"]
    );
    let c2 = page2.next_cursor.expect("one more row remains");

    let f3 = crate::EventFilter {
        cursor: Some(c2),
        ..Default::default()
    };
    let page3 = s
        .list_events_filtered(Scope::Project("p1"), &f3, 2)
        .unwrap();
    assert_eq!(
        page3
            .events
            .iter()
            .map(|e| e.id.as_str())
            .collect::<Vec<_>>(),
        ["e1"]
    );
    assert!(page3.next_cursor.is_none(), "last page has no cursor");
    // No duplicates, no skips across the session (e6 correctly excluded — it's newer than the cursor).
}

#[test]
fn filtered_listing_ands_all_predicates() {
    let s = SqliteStore::open_in_memory().unwrap();
    let mut a = ev("p1", "claude-haiku-4-5", 1, 1, 0.0);
    a.id = "a".into();
    a.provider = "anthropic".into();
    a.name = Some("summarize".into());
    a.trace_id = Some("t-a".into());
    let mut b = ev("p1", "gpt-4o", 1, 1, 0.0);
    b.id = "b".into();
    b.provider = "openai".into();
    b.name = Some("classify".into());
    b.trace_id = Some("t-b".into());
    s.insert_event(&a).unwrap();
    s.insert_event(&b).unwrap();

    let by_provider = crate::EventFilter {
        provider: Some("openai".into()),
        ..Default::default()
    };
    let r = s
        .list_events_filtered(Scope::Project("p1"), &by_provider, 50)
        .unwrap();
    assert_eq!(r.events.len(), 1);
    assert_eq!(r.events[0].id, "b");

    let by_model_and_name = crate::EventFilter {
        model: Some("claude-haiku-4-5".into()),
        name: Some("summarize".into()),
        ..Default::default()
    };
    let r = s
        .list_events_filtered(Scope::Project("p1"), &by_model_and_name, 50)
        .unwrap();
    assert_eq!(r.events.len(), 1);
    assert_eq!(r.events[0].id, "a");

    // Contradictory predicates → empty.
    let none = crate::EventFilter {
        provider: Some("openai".into()),
        name: Some("summarize".into()),
        ..Default::default()
    };
    assert!(s
        .list_events_filtered(Scope::Project("p1"), &none, 50)
        .unwrap()
        .events
        .is_empty());
}

#[test]
fn windowed_filter_and_cost_summary_respect_since_inclusive_until_exclusive() {
    use lighttrack_core::time::Timestamp;
    let s = SqliteStore::open_in_memory().unwrap();
    let at = |h: u32, id: &str| {
        let mut e = ev("p1", "m", 1, 1, 1.0);
        e.id = id.into();
        e.ts = Timestamp::with_ymd_and_hms(2026, 1, 1, h, 0, 0).unwrap();
        e
    };
    for (h, id) in [(1, "h1"), (2, "h2"), (3, "h3")] {
        s.insert_event(&at(h, id)).unwrap();
    }
    let since = Timestamp::with_ymd_and_hms(2026, 1, 1, 2, 0, 0).unwrap();
    let until = Timestamp::with_ymd_and_hms(2026, 1, 1, 3, 0, 0).unwrap();

    // [since, until): h2 only (h1 before since, h3 at until is excluded).
    let f = crate::EventFilter {
        since: Some(since),
        until: Some(until),
        ..Default::default()
    };
    let r = s
        .list_events_filtered(Scope::Project("p1"), &f, 50)
        .unwrap();
    assert_eq!(
        r.events.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(),
        ["h2"]
    );

    let costs = s
        .cost_summary_windowed(Scope::Project("p1"), Some(since), Some(until))
        .unwrap();
    assert_eq!(costs.len(), 1);
    assert_eq!(costs[0].calls, 1, "only h2 falls in the window");

    // No bounds == full history (matches cost_summary).
    let all = s
        .cost_summary_windowed(Scope::Project("p1"), None, None)
        .unwrap();
    assert_eq!(all[0].calls, 3);
}

#[test]
fn insert_list_cost_roundtrip() {
    let s = SqliteStore::open_in_memory().unwrap();
    s.insert_event(&ev("p1", "claude-haiku-4-5", 100, 50, 0.001))
        .unwrap();
    s.insert_event(&ev("p1", "claude-haiku-4-5", 200, 80, 0.002))
        .unwrap();
    s.insert_event(&ev("p2", "claude-opus-4-8", 10, 5, 0.01))
        .unwrap();

    assert_eq!(s.list_events(Scope::Operator, 10).unwrap().len(), 3);
    let p1 = s.list_events(Scope::Project("p1"), 10).unwrap();
    assert_eq!(p1.len(), 2);
    assert_eq!(p1[0].project_id, "p1");
    assert_eq!(p1[0].tags, vec!["smoke".to_string()]);
    assert_eq!(p1[0].metadata, serde_json::json!({"k":"v"}));

    let costs = s.cost_summary(Scope::Project("p1")).unwrap();
    assert_eq!(costs.len(), 1);
    assert_eq!(costs[0].calls, 2);
    assert_eq!(costs[0].input_tokens, 300);
    assert!((costs[0].cost_usd - 0.003).abs() < 1e-9);
}

#[test]
fn usecase_costs_groups_by_name_with_fallback_and_window() {
    let s = SqliteStore::open_in_memory().unwrap();

    // Two named use-cases (one with 2 calls) + one un-named call, all in p1.
    let mut a1 = ev("p1", "claude-haiku-4-5", 100, 50, 0.001);
    a1.name = Some("summarize".into());
    let mut a2 = ev("p1", "claude-haiku-4-5", 200, 80, 0.002);
    a2.name = Some("summarize".into());
    let mut b1 = ev("p1", "claude-opus-4-8", 10, 5, 0.01);
    b1.name = Some("classify".into());
    let unnamed = ev("p1", "gpt-4o-mini", 5, 5, 0.0001); // name: None → model-fallback bucket
    for e in [&a1, &a2, &b1, &unnamed] {
        s.insert_event(e).unwrap();
    }

    // Grouped by (name, provider, model): summarize + classify + the un-named bucket = 3 rows.
    let rows = s.usecase_costs(Scope::Project("p1"), None).unwrap();
    assert_eq!(rows.len(), 3);
    let summarize = rows
        .iter()
        .find(|r| r.name.as_deref() == Some("summarize"))
        .unwrap();
    assert_eq!(summarize.calls, 2);
    assert_eq!(summarize.input_tokens, 300);
    assert_eq!(summarize.model, "claude-haiku-4-5");
    assert!((summarize.cost_usd - 0.003).abs() < 1e-9);
    // The un-named call rolls up under a name=None row (keyed by its model).
    assert!(rows
        .iter()
        .any(|r| r.name.is_none() && r.model == "gpt-4o-mini"));

    // Windowing: a call stamped 10 days ago is excluded by a 7-day `since`.
    let mut old = ev("p1", "claude-haiku-4-5", 1, 1, 0.5);
    old.name = Some("summarize".into());
    old.ts = Timestamp::now() - lighttrack_core::time::Duration::days(10);
    s.insert_event(&old).unwrap();
    let since = Timestamp::now() - lighttrack_core::time::Duration::days(7);
    let windowed = s.usecase_costs(Scope::Project("p1"), Some(since)).unwrap();
    let summ_win = windowed
        .iter()
        .find(|r| r.name.as_deref() == Some("summarize"))
        .unwrap();
    assert_eq!(
        summ_win.calls, 2,
        "the 10-day-old call is outside the 7-day window"
    );
}

#[test]
fn trace_rollup_groups_events_and_scores() {
    use lighttrack_core::{Score, ScoreKind};

    let s = SqliteStore::open_in_memory().unwrap();

    // A two-span trace for p1: a root call + a child call. Give them distinct span ids/parents.
    let mut root = ev("p1", "claude-haiku-4-5", 100, 50, 0.001);
    root.trace_id = Some("tr-1".into());
    root.span_id = Some("s-root".into());
    root.parent_span_id = None;
    let mut child = ev("p1", "claude-opus-4-8", 200, 80, 0.004);
    child.trace_id = Some("tr-1".into());
    child.span_id = Some("s-child".into());
    child.parent_span_id = Some("s-root".into());
    // An unrelated single-span trace, and a trace for another project.
    let mut other = ev("p1", "claude-haiku-4-5", 10, 5, 0.0005);
    other.trace_id = Some("tr-2".into());
    let mut foreign = ev("p2", "claude-haiku-4-5", 10, 5, 0.01);
    foreign.trace_id = Some("tr-3".into());
    for e in [&root, &child, &other, &foreign] {
        s.insert_event(e).unwrap();
    }

    // Listing is per-project and one row per trace, newest first.
    let traces = s.list_traces(Scope::Project("p1"), 10).unwrap();
    assert_eq!(traces.len(), 2, "two distinct p1 traces");
    let t1 = traces
        .iter()
        .find(|t| t.trace_id == "tr-1")
        .expect("tr-1 present");
    assert_eq!(t1.spans, 2);
    assert!((t1.cost_usd - 0.005).abs() < 1e-9);
    assert_eq!(t1.total_tokens, 430);
    assert_eq!(t1.models.len(), 2, "two distinct models in the trace");

    // The rollup nests child under root and totals the trace.
    let trace = s
        .get_trace(Scope::Project("p1"), "tr-1", MAX_TRACE_SPANS)
        .unwrap()
        .expect("get_trace Some");
    assert_eq!(trace.totals.spans, 2);
    assert_eq!(trace.spans.len(), 1, "single root span");
    assert_eq!(trace.spans[0].children.len(), 1, "child nests under root");
    assert!(
        s.get_trace(Scope::Project("p1"), "nope", MAX_TRACE_SPANS)
            .unwrap()
            .is_none(),
        "unknown trace -> None"
    );

    // A per-call score on the child + a whole-trace score anchored to the root both surface via join.
    let mk_score = |event_id: &str, rubric: &str| Score {
        id: new_id(),
        project_id: "p1".into(),
        event_id: Some(event_id.into()),
        rubric: rubric.into(),
        rubric_id: None,
        kind: ScoreKind::Trace,
        value: 0.8,
        max: 1.0,
        pass: Some(true),
        reasoning: None,
        detail: None,
        run_id: None,
        case_index: None,
        scored_by: "judge".into(),
        cost_usd: Some(0.0001),
        created_at: Timestamp::now(),
    };
    s.insert_score(&mk_score(&child.id, "call-quality"))
        .unwrap();
    s.insert_score(&mk_score(&root.id, "trace-coherence"))
        .unwrap();
    let scores = s.list_trace_scores(Scope::Project("p1"), "tr-1").unwrap();
    assert_eq!(
        scores.len(),
        2,
        "both the per-call and whole-trace scores join to the trace"
    );
}

#[test]
fn list_and_detail_report_the_same_duration_and_status() {
    use lighttrack_core::time::Timestamp;

    let s = SqliteStore::open_in_memory().unwrap();
    // The exact case that drifted: the LAST span has real latency. `MAX(ts) - MIN(ts)` says 2000ms;
    // the honest end (`max(ts + latency)`) is 2000 + 750. The last span also errored, so the status
    // rule is exercised on both sides too.
    let mk = |sec: u32, id: &str, latency: u64, status: lighttrack_core::Status| {
        let mut e = ev("p1", "claude-haiku-4-5", 10, 5, 0.001);
        e.id = id.into();
        e.trace_id = Some("tr-dur".into());
        e.span_id = Some(id.into());
        e.latency_ms = Some(latency);
        e.status = status;
        e.ts = Timestamp::with_ymd_and_hms(2026, 1, 1, 0, 0, sec).unwrap();
        e
    };
    s.insert_event(&mk(0, "e0", 120, lighttrack_core::Status::Success))
        .unwrap();
    s.insert_event(&mk(2, "e1", 750, lighttrack_core::Status::Error))
        .unwrap();

    let listed = s
        .list_traces(Scope::Project("p1"), 10)
        .unwrap()
        .into_iter()
        .find(|t| t.trace_id == "tr-dur")
        .expect("trace listed");
    let detail = s
        .get_trace(Scope::Project("p1"), "tr-dur", MAX_TRACE_SPANS)
        .unwrap()
        .expect("detail");

    assert_eq!(
        listed.duration_ms, 2750,
        "the last span's latency counts in the LIST too"
    );
    assert_eq!(
        listed.duration_ms, detail.duration_ms,
        "list and detail must agree on duration"
    );
    assert_eq!(listed.status, detail.status, "and on status");
    assert_eq!(listed.status, "error");
    assert_eq!(listed.spans, detail.totals.spans);
}

#[test]
fn a_runaway_trace_is_clipped_and_says_so() {
    use lighttrack_core::time::Timestamp;

    let s = SqliteStore::open_in_memory().unwrap();
    for i in 0..7u32 {
        let mut e = ev("p1", "claude-haiku-4-5", 10, 5, 0.001);
        e.id = format!("e{i}");
        e.trace_id = Some("tr-loop".into());
        e.span_id = Some(format!("s{i}"));
        e.ts = Timestamp::with_ymd_and_hms(2026, 1, 1, 0, 0, i).unwrap();
        s.insert_event(&e).unwrap();
    }

    let clipped = s
        .get_trace(Scope::Project("p1"), "tr-loop", 3)
        .unwrap()
        .expect("detail");
    assert!(
        clipped.spans_truncated,
        "a clipped trace must never read as complete"
    );
    assert_eq!(clipped.spans_total, 7, "the true span count is reported");
    assert_eq!(clipped.spans_logged, 3);
    assert_eq!(clipped.totals.spans, 3);
    // The head of the trace is what survives, so the entry-point span is still there to anchor a score.
    assert_eq!(clipped.root_event_id(), Some("e0"));

    let whole = s
        .get_trace(Scope::Project("p1"), "tr-loop", MAX_TRACE_SPANS)
        .unwrap()
        .expect("detail");
    assert!(!whole.spans_truncated);
    assert_eq!((whole.spans_total, whole.spans_logged), (7, 7));
}

#[test]
fn colliding_trace_id_across_projects_stays_separate() {
    use lighttrack_core::{Score, ScoreKind};

    let s = SqliteStore::open_in_memory().unwrap();
    // The ACCIDENTAL case: two tenants both use the natural upstream request id "req-1". p2's event
    // is the OLDEST, which under the old project-agnostic read decided the merged trace's owner.
    let mut theirs = ev("p2", "claude-opus-4-8", 999, 999, 9.99);
    theirs.id = "e-theirs".into();
    theirs.trace_id = Some("req-1".into());
    theirs.span_id = Some("s-theirs".into());
    theirs.ts = Timestamp::now() - lighttrack_core::time::Duration::seconds(60);
    theirs.input = Some("their private prompt".into());
    let mut ours = ev("p1", "claude-haiku-4-5", 10, 5, 0.001);
    ours.id = "e-ours".into();
    ours.trace_id = Some("req-1".into());
    ours.span_id = Some("s-ours".into());
    for e in [&theirs, &ours] {
        s.insert_event(e).unwrap();
    }

    let mine = s
        .get_trace(Scope::Project("p1"), "req-1", MAX_TRACE_SPANS)
        .unwrap()
        .expect("p1 sees its own trace");
    assert_eq!(
        mine.project_id, "p1",
        "the older foreign event must not claim the trace"
    );
    assert_eq!(
        mine.totals.spans, 1,
        "only p1's span is visible: {:?}",
        mine.spans
    );
    assert!(
        (mine.totals.cost_usd - 0.001).abs() < 1e-9,
        "no foreign cost leaks in"
    );

    let theirs_view = s
        .get_trace(Scope::Project("p2"), "req-1", MAX_TRACE_SPANS)
        .unwrap()
        .expect("p2 sees its own trace");
    assert_eq!(theirs_view.totals.spans, 1);
    assert_eq!(theirs_view.project_id, "p2");

    // A third project sees nothing at all — not an empty-but-existing trace, None.
    assert!(s
        .get_trace(Scope::Project("p3"), "req-1", MAX_TRACE_SPANS)
        .unwrap()
        .is_none());

    // Unscoped (admin/dev) keeps the deliberate cross-project view.
    let merged = s
        .get_trace(Scope::Operator, "req-1", MAX_TRACE_SPANS)
        .unwrap()
        .expect("operator view");
    assert_eq!(
        merged.totals.spans, 2,
        "admin/dev still see every project's spans"
    );

    // Scores are scoped on the same terms.
    let score = Score {
        id: new_id(),
        project_id: "p2".into(),
        event_id: Some("e-theirs".into()),
        rubric: "their-rubric".into(),
        rubric_id: None,
        kind: ScoreKind::Freeform,
        value: 1.0,
        max: 1.0,
        pass: Some(true),
        reasoning: None,
        detail: None,
        run_id: None,
        case_index: None,
        scored_by: "judge".into(),
        cost_usd: None,
        created_at: Timestamp::now(),
    };
    s.insert_score(&score).unwrap();
    assert!(
        s.list_trace_scores(Scope::Project("p1"), "req-1")
            .unwrap()
            .is_empty(),
        "p1 must not read p2's verdicts through a colliding trace id"
    );
    assert_eq!(
        s.list_trace_scores(Scope::Project("p2"), "req-1")
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        s.list_trace_scores(Scope::Operator, "req-1").unwrap().len(),
        1,
        "operator view unchanged"
    );
}

#[test]
fn trace_list_and_detail_models_match_first_seen_order() {
    use lighttrack_core::time::Timestamp;

    let s = SqliteStore::open_in_memory().unwrap();
    // One trace, models by timestamp: beta (t0), alpha (t1), beta again (t2). Distinct first-seen
    // order is therefore [beta, alpha] — GROUP_CONCAT(DISTINCT ...) gave no such guarantee.
    let mk = |sec: u32, model: &str, id: &str| {
        let mut e = ev("p1", model, 1, 1, 0.0);
        e.id = id.into();
        e.trace_id = Some("tr-order".into());
        e.ts = Timestamp::with_ymd_and_hms(2026, 1, 1, 0, 0, sec).unwrap();
        e
    };
    s.insert_event(&mk(0, "beta", "e0")).unwrap();
    s.insert_event(&mk(1, "alpha", "e1")).unwrap();
    s.insert_event(&mk(2, "beta", "e2")).unwrap();

    let list = s.list_traces(Scope::Project("p1"), 10).unwrap();
    let listed = list
        .iter()
        .find(|t| t.trace_id == "tr-order")
        .expect("trace listed");
    let detail = s
        .get_trace(Scope::Project("p1"), "tr-order", MAX_TRACE_SPANS)
        .unwrap()
        .expect("trace detail");

    assert_eq!(
        listed.models,
        vec!["beta".to_string(), "alpha".to_string()],
        "first-seen order"
    );
    assert_eq!(
        listed.models, detail.models,
        "list and detail agree on model ordering"
    );
}

#[test]
fn trace_queries_use_indexes_not_full_scan() {
    // Prove (via EXPLAIN QUERY PLAN) the trace read paths hit an index rather than scanning the
    // whole events table. Runs against a raw connection seeded with the shipped schema.
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    super::schema::apply(&conn).unwrap();

    let plan = |sql: &str| -> String {
        let mut stmt = conn.prepare(&format!("EXPLAIN QUERY PLAN {sql}")).unwrap();
        let detail = stmt
            .query_map([], |r| r.get::<_, String>(3))
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap();
        detail.join(" | ")
    };

    // list_by_trace, unscoped (admin/dev): WHERE trace_id = ? — served by idx_events_trace (a
    // SEARCH, never a full SCAN).
    let by_trace = plan("SELECT id FROM events WHERE trace_id = 'x' ORDER BY ts ASC");
    assert!(
        by_trace.contains("USING INDEX idx_events_trace"),
        "list_by_trace plan: {by_trace}"
    );

    // list_by_trace, project-scoped (the normal path): the composite idx_events_project_trace serves
    // both predicates, so scoping the read by project keeps it proportional to the trace. Left free
    // the planner picks idx_events_project_ts and filters trace_id across the whole project, hence
    // the INDEXED BY the query carries.
    let scoped = plan(
        "SELECT id FROM events INDEXED BY idx_events_project_trace \
         WHERE trace_id = 'x' AND project_id = 'p' ORDER BY ts ASC",
    );
    assert!(
        scoped.contains("idx_events_project_trace"),
        "project-scoped list_by_trace must still use the composite index: {scoped}"
    );

    // list_trace_summaries (project-scoped): filter project_id + GROUP BY trace_id — served by the
    // new composite idx_events_project_trace instead of scanning + building a grouping b-tree.
    let summaries = plan(
        "SELECT trace_id, COUNT(*) FROM events WHERE trace_id IS NOT NULL AND trace_id <> '' \
         AND project_id = 'p' GROUP BY trace_id ORDER BY MAX(ts) DESC LIMIT 10",
    );
    assert!(
        summaries.contains("idx_events_project_trace"),
        "list_trace_summaries plan should use the composite index: {summaries}"
    );
}

#[test]
fn trace_filters_and_keyset_pagination() {
    use lighttrack_core::time::Timestamp;

    let s = SqliteStore::open_in_memory().unwrap();
    // One single-span trace each, at distinct `ended` seconds, with distinct cost + status.
    let mk = |trace: &str, sec: u32, cost: f64, status: Status| {
        let mut e = ev("p1", "m", 1, 1, cost);
        e.id = format!("{trace}-{sec}");
        e.trace_id = Some(trace.into());
        e.span_id = Some(format!("s-{trace}"));
        e.status = status;
        e.ts = Timestamp::with_ymd_and_hms(2026, 1, 1, 0, 0, sec).unwrap();
        // Pages key on first arrival (`MIN(received_at)`), so the fixture makes arrival follow `ts`.
        e.received_at = e.ts;
        e
    };
    s.insert_event(&mk("tr-a", 10, 0.01, Status::Success))
        .unwrap();
    s.insert_event(&mk("tr-b", 20, 0.05, Status::Error))
        .unwrap();
    s.insert_event(&mk("tr-c", 30, 0.10, Status::Success))
        .unwrap();
    s.insert_event(&mk("tr-d", 40, 0.20, Status::Error))
        .unwrap();

    let ids = |p: &crate::TracePage| {
        p.traces
            .iter()
            .map(|t| t.trace_id.clone())
            .collect::<Vec<_>>()
    };

    // Keyset page 1 (limit 2): newest `ended` first, with a next cursor.
    let f = TraceFilter::default();
    let p1 = s.list_traces_filtered(Scope::Project("p1"), &f, 2).unwrap();
    assert_eq!(ids(&p1), vec!["tr-d", "tr-c"]);
    let cursor = p1.next_cursor.clone().expect("more pages remain");

    // Cursor stability across inserts: a brand-new *newer* trace (tr-e@50) and an older one
    // (tr-f@25) land after page 1. Continuing from the cursor returns only traces strictly older
    // than tr-c@30 — tr-e is not duplicated onto page 2, and nothing already returned reappears.
    s.insert_event(&mk("tr-e", 50, 0.30, Status::Success))
        .unwrap();
    s.insert_event(&mk("tr-f", 25, 0.02, Status::Success))
        .unwrap();
    let f2 = TraceFilter {
        cursor: Some(cursor),
        ..Default::default()
    };
    let p2 = s
        .list_traces_filtered(Scope::Project("p1"), &f2, 10)
        .unwrap();
    assert_eq!(
        ids(&p2),
        vec!["tr-f", "tr-b", "tr-a"],
        "keyset continues past cursor, no dup/skip"
    );
    assert!(p2.next_cursor.is_none(), "last page has no cursor");

    // status filter (aggregate-level HAVING).
    let err = s
        .list_traces_filtered(
            Scope::Project("p1"),
            &TraceFilter {
                status: Some("error".into()),
                ..Default::default()
            },
            10,
        )
        .unwrap();
    assert_eq!(ids(&err), vec!["tr-d", "tr-b"]);
    let ok = s
        .list_traces_filtered(
            Scope::Project("p1"),
            &TraceFilter {
                status: Some("success".into()),
                ..Default::default()
            },
            10,
        )
        .unwrap();
    assert_eq!(ids(&ok), vec!["tr-e", "tr-c", "tr-f", "tr-a"]);

    // min_cost filter.
    let costly = s
        .list_traces_filtered(
            Scope::Project("p1"),
            &TraceFilter {
                min_cost: Some(0.10),
                ..Default::default()
            },
            10,
        )
        .unwrap();
    assert_eq!(ids(&costly), vec!["tr-e", "tr-d", "tr-c"]);

    // since/until on the `ended` bound.
    let since = Timestamp::with_ymd_and_hms(2026, 1, 1, 0, 0, 26).unwrap();
    let recent = s
        .list_traces_filtered(
            Scope::Project("p1"),
            &TraceFilter {
                since: Some(since),
                ..Default::default()
            },
            10,
        )
        .unwrap();
    assert_eq!(ids(&recent), vec!["tr-e", "tr-d", "tr-c"], "ended >= 26");
    let until = Timestamp::with_ymd_and_hms(2026, 1, 1, 0, 0, 26).unwrap();
    let older = s
        .list_traces_filtered(
            Scope::Project("p1"),
            &TraceFilter {
                until: Some(until),
                ..Default::default()
            },
            10,
        )
        .unwrap();
    assert_eq!(ids(&older), vec!["tr-f", "tr-b", "tr-a"], "ended < 26");

    // filter + cursor combined: paginate the error traces one at a time.
    let e1 = s
        .list_traces_filtered(
            Scope::Project("p1"),
            &TraceFilter {
                status: Some("error".into()),
                ..Default::default()
            },
            1,
        )
        .unwrap();
    assert_eq!(ids(&e1), vec!["tr-d"]);
    let e2 = s
        .list_traces_filtered(
            Scope::Project("p1"),
            &TraceFilter {
                status: Some("error".into()),
                cursor: e1.next_cursor,
                ..Default::default()
            },
            1,
        )
        .unwrap();
    assert_eq!(ids(&e2), vec!["tr-b"]);
    assert!(e2.next_cursor.is_none());
}

#[test]
fn trace_since_prunes_to_in_window_spans() {
    use lighttrack_core::time::Timestamp;

    let s = SqliteStore::open_in_memory().unwrap();
    // A trace straddling the window start: one span at :05 (cost 1.0), one at :32 (cost 2.0).
    let span = |sec: u32, cost: f64| {
        let mut e = ev("p1", "m", 1, 1, cost);
        e.id = format!("strad-{sec}");
        e.trace_id = Some("tr-strad".into());
        e.span_id = Some(format!("s-{sec}"));
        e.ts = Timestamp::with_ymd_and_hms(2026, 1, 1, 0, 0, sec).unwrap();
        e
    };
    s.insert_event(&span(5, 1.0)).unwrap();
    s.insert_event(&span(32, 2.0)).unwrap();

    let since = Timestamp::with_ymd_and_hms(2026, 1, 1, 0, 0, 15).unwrap();
    let page = s
        .list_traces_filtered(
            Scope::Project("p1"),
            &TraceFilter {
                since: Some(since),
                ..Default::default()
            },
            10,
        )
        .unwrap();
    // Set membership stays correct (ended = :32 >= :15), but the rollup reflects only in-window spans.
    assert_eq!(page.traces.len(), 1);
    let t = &page.traces[0];
    assert_eq!(t.spans, 1, "pre-window span pruned from the rollup");
    assert!(
        (t.cost_usd - 2.0).abs() < 1e-9,
        "only in-window cost counted"
    );
}

#[test]
fn projects_keys_limits_usage() {
    let s = SqliteStore::open_in_memory().unwrap();
    let now = Timestamp::now();

    let proj = Project {
        id: "p1".into(),
        name: "demo".into(),
        enabled: true,
        redaction: Redaction::None,
        collective_opt_in: false,
        require_trusted_judge: false,
        archived_at: None,
        created_at: now,
    };
    s.create_project(&proj).unwrap();
    assert_eq!(s.list_projects().unwrap().len(), 1);
    assert!(s.get_project("p1").unwrap().is_some());
    assert!(s.get_project("nope").unwrap().is_none());

    let key = ApiKey {
        id: "k1".into(),
        project_id: "p1".into(),
        name: "default".into(),
        prefix: "abc12345".into(),
        key_hash: "salt:hash".into(),
        created_at: now,
        last_used_at: None,
        revoked: false,
        scopes: lighttrack_core::default_scopes(),
        expires_at: None,
    };
    s.create_api_key(&key).unwrap();
    assert_eq!(
        s.find_api_key_by_prefix("abc12345")
            .unwrap()
            .unwrap()
            .project_id,
        "p1"
    );
    assert!(s.find_api_key_by_prefix("zzz").unwrap().is_none());

    let rule = LimitRule {
        id: "r1".into(),
        project_id: "p1".into(),
        metric: LimitMetric::CostUsd,
        window: LimitWindow::Hour,
        threshold: Threshold::Fixed(0.005),
        action: LimitAction::Alert,
        enabled: true,
        warn_at: None,
        scope: None,
        escalation: None,
        escalated_until: None,
        origin: None,
        expires_at: None,
    };
    s.create_limit_rule(&rule).unwrap();
    assert_eq!(s.list_limit_rules("p1", true).unwrap().len(), 1);

    s.insert_event(&ev("p1", "claude-haiku-4-5", 1000, 500, 0.0035))
        .unwrap();
    s.insert_event(&ev("p1", "claude-haiku-4-5", 2000, 200, 0.00165))
        .unwrap();

    let u = s
        .usage_since("p1", LimitWindow::Hour.since(Timestamp::now()))
        .unwrap();
    assert_eq!(u.calls, 2);
    assert_eq!(u.tokens, 3700);
    assert!((u.cost_usd - 0.00515).abs() < 1e-9);
    assert!(rule.evaluate(u.cost_usd).breached);
}

#[test]
fn usage_cache_equals_full_scan_reference_over_randomized_windows() {
    use lighttrack_core::time::{Duration, Timestamp};
    use lighttrack_core::LimitScope;

    // The incremental admission cache must be byte-for-byte equivalent to the full-scan reference
    // (`usage_since` / `usage_since_scoped`). We drive both over randomized event sets whose
    // timestamps straddle window boundaries, across multiple scopes, interleaving inserts with reads
    // at a *monotonically advancing* `now` so the incremental load path AND the eviction path (events
    // leaving the window) are exercised repeatedly. Costs are dyadic rationals (multiples of 0.25),
    // so f64 sums are exact regardless of summation order — hence exact equality, not a tolerance.
    let s = SqliteStore::open_in_memory().unwrap();
    let mut cache = super::usage_cache::UsageCache::default();
    let conn = s.conn.lock().unwrap();

    // Deterministic LCG (no dev-dependency) so any failure reproduces.
    let mut seed: u64 = 0x1234_5678_9abc_def0;
    let mut rng = || {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        seed >> 33
    };

    let base = Timestamp::with_ymd_and_hms(2026, 3, 1, 12, 0, 0).unwrap();
    let models = ["m-a", "m-b", "m-c"];
    let names: [Option<&str>; 3] = [Some("x"), Some("y"), None];
    let providers: [lighttrack_core::ProviderId; 2] = ["openai".into(), "anthropic".into()];
    let windows = [LimitWindow::Hour, LimitWindow::Day, LimitWindow::Month];
    let scopes: Vec<Option<LimitScope>> = vec![
        None,
        Some(LimitScope::Model("m-a".into())),
        Some(LimitScope::Model("m-c".into())),
        Some(LimitScope::Provider("openai".into())),
        Some(LimitScope::Name("x".into())),
        Some(LimitScope::Name("y".into())),
        // The two metadata-borne dimensions: they read through `json_extract` in the reference and
        // through the loaded row in the cache, so they are exactly where the two could drift.
        Some(LimitScope::ApiKey("k-1".into())),
        Some(LimitScope::ApiKey("k-2".into())),
        Some(LimitScope::Customer("cus-a".into())),
    ];
    let keys: [Option<&str>; 3] = [Some("k-1"), Some("k-2"), None];
    let customers: [Option<&str>; 2] = [Some("cus-a"), None];

    let mut id_counter = 0u64;
    let mut now = base;
    for round in 0..40 {
        // Insert 0..3 events with timestamps scattered +/- ~40 days around `base` (whole seconds),
        // random model/provider/use-case, dyadic cost.
        for _ in 0..(rng() % 4) {
            id_counter += 1;
            let offset = (rng() % (80 * 24 * 3600)) as i64 - (40 * 24 * 3600);
            let mut e = ev(
                "proj",
                models[(rng() % 3) as usize],
                rng() % 100,
                rng() % 100,
                (rng() % 40) as f64 * 0.25,
            );
            e.id = format!("e-{id_counter}");
            e.provider = providers[(rng() % 2) as usize].clone();
            e.name = names[(rng() % 3) as usize].map(|s| s.to_string());
            e.ts = base + Duration::seconds(offset);
            // Cost provenance is part of the cached total now, so the randomized set has to contain
            // all three kinds: unpriced (no price-book entry → NULL cost), client-self-reported, and
            // book-priced. Otherwise the cache could diverge from the reference exactly where the
            // limit path leans hardest.
            let mut meta = serde_json::Map::new();
            match rng() % 4 {
                0 => e.cost_usd = None,
                1 => {
                    meta.insert("cost_source".into(), "client".into());
                }
                2 => {
                    meta.insert("cost_source".into(), "book".into());
                }
                _ => {}
            }
            if let Some(k) = keys[(rng() % 3) as usize] {
                meta.insert("api_key_id".into(), k.into());
            }
            if let Some(c) = customers[(rng() % 2) as usize] {
                meta.insert("customer_id".into(), c.into());
            }
            if !meta.is_empty() {
                e.metadata = serde_json::Value::Object(meta);
            }
            super::events::insert(&conn, &e).unwrap();
        }
        // Advance `now` forward (monotonic) by up to 2 days, so windows advance and evict.
        now += Duration::seconds((rng() % (2 * 24 * 3600)) as i64);

        for w in windows {
            for sc in &scopes {
                let got = cache.usage(&conn, "proj", w, sc.as_ref(), now).unwrap();
                let want = match sc {
                    None => super::events::usage_since(&conn, "proj", w.since(now)).unwrap(),
                    Some(scope) => {
                        super::events::usage_since_scoped(&conn, "proj", w.since(now), scope)
                            .unwrap()
                    }
                };
                assert_eq!(got.calls, want.calls, "calls: round {round} {w:?} {sc:?}");
                assert_eq!(
                    got.tokens, want.tokens,
                    "tokens: round {round} {w:?} {sc:?}"
                );
                assert_eq!(
                    got.cost_usd, want.cost_usd,
                    "cost: round {round} {w:?} {sc:?}"
                );
                assert_eq!(
                    got.unpriced_calls, want.unpriced_calls,
                    "unpriced: round {round} {w:?} {sc:?}"
                );
                assert_eq!(
                    got.client_cost_usd, want.client_cost_usd,
                    "client cost: round {round} {w:?} {sc:?}"
                );
            }
        }
    }
}

#[test]
fn usage_cache_reset_recovers_rowids_reused_after_a_rollback() {
    // A batch folds its rows into the cache inside the transaction. If that transaction rolls back,
    // SQLite hands the freed rowids to the next inserts (`events.id` is TEXT; the implicit rowid is
    // max+1) — and the cache's `seen_rowid` is already past them, so they would never be folded in.
    // The batch path resets the cache on commit failure; this pins that a reset is what makes the
    // cache equal the reference again, and that without one it silently under-counts.
    let s = SqliteStore::open_in_memory().unwrap();
    let mut cache = super::usage_cache::UsageCache::default();
    let conn = s.conn.lock().unwrap();
    let win = LimitWindow::Day;
    let now = Timestamp::now();

    let tx = conn.unchecked_transaction().unwrap();
    let mut lost = ev("p", "m", 10, 10, 1.0);
    lost.id = "lost".into();
    super::events::insert(&tx, &lost).unwrap();
    let u = cache.usage(&tx, "p", win, None, now).unwrap();
    assert_eq!(u.calls, 1, "folded inside the transaction");
    let lost_rowid: i64 = tx
        .query_row("SELECT MAX(rowid) FROM events", [], |r| r.get(0))
        .unwrap();
    tx.rollback().unwrap();

    // Two fresh events: the first takes the rowid the rollback freed, the second the one after.
    for (id, cost) in [("kept-a", 4.0), ("kept-b", 8.0)] {
        let mut e = ev("p", "m", 10, 10, cost);
        e.id = id.into();
        super::events::insert(&conn, &e).unwrap();
    }
    let first_kept_rowid: i64 = conn
        .query_row("SELECT rowid FROM events WHERE id = 'kept-a'", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(
        first_kept_rowid, lost_rowid,
        "SQLite reused the rolled-back rowid"
    );

    let want = super::events::usage_since(&conn, "p", win.since(now)).unwrap();
    assert_eq!(want.calls, 2);
    assert_eq!(want.cost_usd, 12.0);

    // Without a reset: `lost` is still counted, `kept-a` never is — 2 calls that look right, at
    // the wrong cost. This is the under-count a cap could be walked past.
    let stale = cache.usage(&conn, "p", win, None, now).unwrap();
    assert_eq!(
        stale.cost_usd, 9.0,
        "stale cache: lost(1.0) + kept-b(8.0), kept-a unseen"
    );

    cache.reset();
    let fresh = cache.usage(&conn, "p", win, None, now).unwrap();
    assert_eq!(fresh.calls, want.calls);
    assert_eq!(fresh.cost_usd, want.cost_usd);
}

#[test]
fn usage_cache_evicts_events_leaving_the_window() {
    use lighttrack_core::time::{Duration, Timestamp};
    // The hard part of any incremental design: an event that ages out of the rolling window must be
    // *subtracted* from the running total, not merely left in place. Three events one hour apart; as
    // `now` marches forward, an Hour window should shed them one by one down to exactly zero.
    let s = SqliteStore::open_in_memory().unwrap();
    let mut cache = super::usage_cache::UsageCache::default();
    let conn = s.conn.lock().unwrap();

    let base = Timestamp::with_ymd_and_hms(2026, 4, 1, 0, 0, 0).unwrap();
    for (h, id) in [(0, "a"), (1, "b"), (2, "c")] {
        let mut e = ev("p", "m", 10, 10, 1.0);
        e.id = id.into();
        e.ts = base + Duration::hours(h);
        // The window axis is server arrival time, so that is what has to march forward here.
        e.received_at = e.ts;
        super::events::insert(&conn, &e).unwrap();
    }
    let win = LimitWindow::Hour;
    // now = 02:30 → window [01:30, 02:30): only "c" (02:00) is in range.
    let u = cache
        .usage(&conn, "p", win, None, base + Duration::minutes(150))
        .unwrap();
    assert_eq!(u.calls, 1);
    assert_eq!(u.cost_usd, 1.0);
    // now = 05:00 → window [04:00, 05:00): all three have aged out; total snaps back to exactly zero.
    let u = cache
        .usage(&conn, "p", win, None, base + Duration::hours(5))
        .unwrap();
    assert_eq!(u.calls, 0);
    assert_eq!(u.tokens, 0);
    assert_eq!(u.cost_usd, 0.0);
    // Cross-check the reference agrees at both points.
    let want =
        super::events::usage_since(&conn, "p", win.since(base + Duration::hours(5))).unwrap();
    assert_eq!(want.calls, 0);
}

#[test]
fn a_skewed_client_ts_cannot_move_a_budget_window() {
    use lighttrack_core::time::{Duration, Timestamp};
    // The trust invariant. A client controls `ts`; it must not control which rolling window its spend
    // lands in. Two events arrive NOW but claim to be a year old and a year in the future — both must
    // still be counted by an Hour cap, and neither may be counted twice or dodge it.
    let s = SqliteStore::open_in_memory().unwrap();
    let now = Timestamp::with_ymd_and_hms(2026, 4, 1, 12, 0, 0).unwrap();
    for (id, ts) in [
        ("backdated", now - Duration::days(365)),
        ("future", now + Duration::days(365)),
        ("honest", now),
    ] {
        let mut e = ev("p1", "m", 10, 10, 1.0);
        e.id = id.into();
        e.ts = ts;
        e.received_at = now; // every one of them actually arrived now
        s.insert_event(&e).unwrap();
    }

    // Hour window ending at `now`: all three arrived inside it, whatever they claim about themselves.
    let u = s.usage_since("p1", now - Duration::hours(1)).unwrap();
    assert_eq!(
        u.calls, 3,
        "a backdated or future-dated event must not escape the live window"
    );
    assert_eq!(u.cost_usd, 3.0);

    // And the old, exploitable reading — "window it by the client's ts" — would have seen exactly one
    // call, which is the bypass this keys away from.
    let by_client_ts = s
        .list_events(Scope::Project("p1"), 50)
        .unwrap()
        .into_iter()
        .filter(|e| e.ts >= now - Duration::hours(1) && e.ts <= now)
        .count();
    assert_eq!(
        by_client_ts, 1,
        "sanity: the client-ts view really is the corruptible one"
    );

    // Once the window has moved past arrival time, all three age out together — no straggler pinned
    // in place by a future `ts`.
    let later = s.usage_since("p1", now + Duration::hours(2)).unwrap();
    assert_eq!(later.calls, 0);
}

/// Build `n` events in project `p1` alternating over provider / status / tag / customer / cost, with
/// strictly increasing `ts` so DESC order is deterministic (`e{n}` … `e1`).
#[cfg(test)]
fn seed_query_corpus(s: &SqliteStore, n: u32) {
    use lighttrack_core::time::Timestamp;
    for i in 1..=n {
        let mut e = ev(
            "p1",
            if i % 2 == 0 {
                "gpt-4o"
            } else {
                "claude-haiku-4-5"
            },
            1,
            1,
            0.0,
        );
        e.id = format!("e{i}");
        e.ts = Timestamp::with_ymd_and_hms(2026, 1, 1, 0, 0, 0).unwrap()
            + lighttrack_core::time::Duration::seconds(i as i64);
        e.received_at = e.ts;
        e.provider = if i % 2 == 0 {
            "openai".into()
        } else {
            "anthropic".into()
        };
        e.status = if i % 3 == 0 {
            Status::Error
        } else {
            Status::Success
        };
        e.tags = if i % 4 == 0 {
            vec!["prod".into()]
        } else {
            vec!["production".into()]
        };
        e.cost_usd = Some(i as f64 * 0.01);
        e.metadata =
            serde_json::json!({ "customer_id": if i % 5 == 0 { "acme" } else { "other" } });
        s.insert_event(&e).unwrap();
    }
}

#[test]
fn extended_event_filters_answer_the_operator_questions() {
    let s = SqliteStore::open_in_memory().unwrap();
    seed_query_corpus(&s, 20);
    let f = |mk: crate::EventFilter| {
        s.list_events_filtered(Scope::Project("p1"), &mk, 100)
            .unwrap()
    };

    // "Which calls errored?" — every 3rd of 20.
    let errored = f(crate::EventFilter {
        status: Some("error".into()),
        ..Default::default()
    });
    assert_eq!(errored.events.len(), 6);
    assert!(errored.events.iter().all(|e| e.status == Status::Error));

    // "Which belong to this customer?" — the metadata linkage, not a column.
    let acme = f(crate::EventFilter {
        metadata_key: Some("customer_id".into()),
        metadata_value: Some("acme".into()),
        ..Default::default()
    });
    assert_eq!(acme.events.len(), 4);
    // Key-presence alone matches everything that carries it.
    let any_customer = f(crate::EventFilter {
        metadata_key: Some("customer_id".into()),
        ..Default::default()
    });
    assert_eq!(any_customer.events.len(), 20);
    assert!(f(crate::EventFilter {
        metadata_key: Some("nope".into()),
        ..Default::default()
    })
    .events
    .is_empty());

    // "Which cost more than $0.155?" — inclusive lower bound. (Off a round tenth on purpose: the
    // costs here are i*0.01 in f64, so a threshold that lands exactly on a stored value would be
    // testing float representation rather than the filter.)
    let pricey = f(crate::EventFilter {
        min_cost: Some(0.155),
        ..Default::default()
    });
    assert_eq!(pricey.events.len(), 5, "e16..e20 at $0.16..$0.20");
    assert!(pricey.events.iter().all(|e| e.cost_usd.unwrap() >= 0.155));

    // Tag matching is array MEMBERSHIP: "prod" must not match the event tagged "production".
    let prod = f(crate::EventFilter {
        tag: Some("prod".into()),
        ..Default::default()
    });
    assert_eq!(prod.events.len(), 5, "every 4th");
    assert!(prod
        .events
        .iter()
        .all(|e| e.tags == vec!["prod".to_string()]));

    // "How many match at all?" without paging the whole set: the total is over the MATCH SET, and is
    // independent of the page limit.
    let counted = s
        .list_events_filtered(
            Scope::Project("p1"),
            &crate::EventFilter {
                status: Some("error".into()),
                with_total: true,
                ..Default::default()
            },
            2,
        )
        .unwrap();
    assert_eq!(counted.events.len(), 2, "page respects the limit");
    assert_eq!(
        counted.total,
        Some(6),
        "total counts the whole match set, not the page"
    );
    // Not asked for → not computed.
    assert_eq!(errored.total, None);

    // Predicates AND together, and a contradiction is empty rather than "everything".
    let anded = f(crate::EventFilter {
        provider: Some("openai".into()),
        status: Some("error".into()),
        ..Default::default()
    });
    assert!(anded
        .events
        .iter()
        .all(|e| e.provider.as_str() == "openai" && e.status == Status::Error));
    assert_eq!(
        anded.events.len(),
        3,
        "even AND divisible-by-3 within 1..=20: 6,12,18"
    );
}

#[test]
fn keyset_paging_is_exact_under_every_new_filter_combination() {
    // The risk with new predicates is a cursor that drifts: skipping or repeating rows once a filter
    // is applied. Page every combination end to end at limit 2 and require the concatenation to equal
    // the unpaged result exactly — same rows, same order, no duplicates, no gaps.
    let s = SqliteStore::open_in_memory().unwrap();
    seed_query_corpus(&s, 20);

    let combos: Vec<crate::EventFilter> = vec![
        crate::EventFilter {
            status: Some("error".into()),
            ..Default::default()
        },
        crate::EventFilter {
            tag: Some("prod".into()),
            ..Default::default()
        },
        crate::EventFilter {
            min_cost: Some(0.05),
            ..Default::default()
        },
        crate::EventFilter {
            metadata_key: Some("customer_id".into()),
            metadata_value: Some("acme".into()),
            ..Default::default()
        },
        crate::EventFilter {
            status: Some("success".into()),
            provider: Some("openai".into()),
            min_cost: Some(0.02),
            ..Default::default()
        },
        crate::EventFilter {
            status: Some("error".into()),
            metadata_key: Some("customer_id".into()),
            tag: Some("production".into()),
            with_total: true,
            ..Default::default()
        },
    ];

    for (i, base) in combos.into_iter().enumerate() {
        let all = s
            .list_events_filtered(Scope::Project("p1"), &base, 1000)
            .unwrap();
        let want: Vec<String> = all.events.iter().map(|e| e.id.clone()).collect();

        let mut got: Vec<String> = Vec::new();
        let mut cursor = None;
        loop {
            let f = crate::EventFilter {
                cursor: cursor.clone(),
                ..base.clone()
            };
            let page = s.list_events_filtered(Scope::Project("p1"), &f, 2).unwrap();
            assert!(page.events.len() <= 2, "combo {i}: page over limit");
            if base.with_total {
                assert_eq!(
                    page.total,
                    Some(want.len() as u64),
                    "combo {i}: total is cursor-independent"
                );
            }
            got.extend(page.events.iter().map(|e| e.id.clone()));
            match page.next_cursor {
                Some(c) => cursor = Some(c),
                None => break,
            }
        }
        assert_eq!(
            got, want,
            "combo {i}: paged traversal must equal the unpaged result"
        );
        let uniq: std::collections::HashSet<_> = got.iter().collect();
        assert_eq!(uniq.len(), got.len(), "combo {i}: a row was served twice");
    }
}

#[test]
fn high_cardinality_event_filters_seek_an_index_instead_of_scanning() {
    // Complexity evidence. Before the composites, a provider/model/status-only predicate fell back to
    // a residual scan of the whole project-ts range — every row of the project read and discarded.
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    super::schema::apply(&conn).unwrap();
    let plan_of = |sql: &str| -> String {
        let mut stmt = conn.prepare(&format!("EXPLAIN QUERY PLAN {sql}")).unwrap();
        let rows = stmt
            .query_map([], |r| r.get::<_, String>(3))
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap();
        rows.join(" | ")
    };
    for (col, idx) in [
        ("provider", "idx_events_project_provider_ts"),
        ("model", "idx_events_project_model_ts"),
        ("status", "idx_events_project_status_ts"),
    ] {
        let plan = plan_of(&format!(
            "SELECT id FROM events WHERE project_id = 'p1' AND {col} = 'x' \
             ORDER BY ts DESC, id DESC LIMIT 51"
        ));
        assert!(
            plan.contains(idx),
            "{col} filter should seek {idx}, plan was: {plan}"
        );
        assert!(
            plan.contains("SEARCH"),
            "{col} filter should be an index SEARCH, not a SCAN: {plan}"
        );
        assert!(
            !plan.contains("SCAN events"),
            "{col} filter fell back to a table scan: {plan}"
        );
    }
}

#[test]
fn unported_backends_refuse_extended_filters_rather_than_answering_wrongly() {
    // The trait default must never hand back an unfiltered page as if it had honored the predicate.
    let plain = crate::EventFilter {
        model: Some("m".into()),
        ..Default::default()
    };
    assert_eq!(
        plain.unsupported_extension(),
        None,
        "the original fields stay universally supported"
    );
    for f in [
        crate::EventFilter {
            status: Some("error".into()),
            ..Default::default()
        },
        crate::EventFilter {
            tag: Some("prod".into()),
            ..Default::default()
        },
        crate::EventFilter {
            metadata_key: Some("customer_id".into()),
            ..Default::default()
        },
        crate::EventFilter {
            min_cost: Some(1.0),
            ..Default::default()
        },
        crate::EventFilter {
            with_total: true,
            ..Default::default()
        },
    ] {
        assert!(
            f.unsupported_extension().is_some(),
            "{f:?} must be flagged as an extension"
        );
    }
}

#[test]
fn usage_cache_load_uses_rowid_range_not_full_scan() {
    // Complexity evidence: the per-ingest load rides the integer primary key as a range scan
    // (`rowid > seen`), so its cost is O(events since the last check) — never a full window SCAN.
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    super::schema::apply(&conn).unwrap();
    let mut stmt = conn
        .prepare(
            "EXPLAIN QUERY PLAN SELECT rowid, project_id, provider, model, name, ts, cost_usd, \
             (input_tokens + output_tokens) FROM events WHERE rowid > 5 ORDER BY rowid",
        )
        .unwrap();
    let plan = stmt
        .query_map([], |r| r.get::<_, String>(3))
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap()
        .join(" | ");
    assert!(
        plan.contains("USING INTEGER PRIMARY KEY"),
        "incremental load should be a rowid range scan, got: {plan}"
    );
    assert!(
        !plan.contains("SCAN events"),
        "load must not full-scan events, got: {plan}"
    );
}

#[test]
fn insert_event_checked_enforces_caps() {
    let s = SqliteStore::open_in_memory().unwrap();

    // No rules: admitted and recorded.
    let a = s
        .insert_event_checked(&ev("p1", "claude-haiku-4-5", 100, 50, 1.0))
        .unwrap();
    assert!(a.admitted);
    assert!(a.statuses.is_empty());

    // Block on calls, threshold 2: the 2nd call would push usage-with-this-event to 2 >= 2 -> reject.
    s.create_limit_rule(&LimitRule {
        id: "r-block".into(),
        project_id: "p1".into(),
        metric: LimitMetric::Calls,
        window: LimitWindow::Hour,
        threshold: Threshold::Fixed(2.0),
        action: LimitAction::Block,
        enabled: true,
        warn_at: None,
        scope: None,
        escalation: None,
        escalated_until: None,
        origin: None,
        expires_at: None,
    })
    .unwrap();
    let blocked = s
        .insert_event_checked(&ev("p1", "claude-haiku-4-5", 1, 1, 0.0))
        .unwrap();
    assert!(!blocked.admitted, "Block rejects the over-cap event");
    assert!(blocked.statuses.iter().any(|st| st.rejects_ingest()));

    // The rejected event is not recorded: still exactly one event for p1.
    assert_eq!(
        s.list_events(Scope::Project("p1"), 10).unwrap().len(),
        1,
        "rejected event not persisted"
    );
    let u = s
        .usage_since("p1", LimitWindow::Hour.since(Timestamp::now()))
        .unwrap();
    assert_eq!(u.calls, 1);

    // A different project is unaffected by p1's cap.
    let other = s
        .insert_event_checked(&ev("p2", "claude-haiku-4-5", 1, 1, 0.0))
        .unwrap();
    assert!(other.admitted, "limits are per-project");
}

#[test]
fn limit_rule_update_delete_and_toggle() {
    let s = SqliteStore::open_in_memory().unwrap();
    let mut rule = LimitRule {
        id: "r1".into(),
        project_id: "p1".into(),
        metric: LimitMetric::Calls,
        window: LimitWindow::Hour,
        threshold: Threshold::Fixed(2.0),
        action: LimitAction::Block,
        enabled: true,
        warn_at: None,
        scope: None,
        escalation: None,
        escalated_until: None,
        origin: None,
        expires_at: None,
    };
    s.create_limit_rule(&rule).unwrap();

    // get round-trips.
    let got = s.get_limit_rule(Scope::Operator, "r1").unwrap().unwrap();
    assert_eq!(got.threshold, Threshold::Fixed(2.0));
    assert!(s.get_limit_rule(Scope::Operator, "nope").unwrap().is_none());

    // Update raises the threshold and switches the action; the row reads back changed.
    rule.threshold = Threshold::Fixed(9.0);
    rule.action = LimitAction::Alert;
    assert!(
        s.update_limit_rule(Scope::Operator, &rule).unwrap(),
        "existing row updates"
    );
    let got = s.get_limit_rule(Scope::Operator, "r1").unwrap().unwrap();
    assert_eq!(got.threshold, Threshold::Fixed(9.0));
    assert_eq!(got.action, LimitAction::Alert);
    // Updating an unknown id reports no row matched (the API maps that to 404).
    let mut ghost = rule.clone();
    ghost.id = "ghost".into();
    assert!(!s.update_limit_rule(Scope::Operator, &ghost).unwrap());

    // Toggling disabled stops it from enforcing: a Block rule at threshold 1 admits when disabled.
    let block = LimitRule {
        id: "r-block".into(),
        project_id: "p2".into(),
        metric: LimitMetric::Calls,
        window: LimitWindow::Hour,
        threshold: Threshold::Fixed(1.0),
        action: LimitAction::Block,
        enabled: false,
        warn_at: None,
        scope: None,
        escalation: None,
        escalated_until: None,
        origin: None,
        expires_at: None,
    };
    s.create_limit_rule(&block).unwrap();
    let a = s
        .insert_event_checked(&ev("p2", "claude-haiku-4-5", 1, 1, 0.0))
        .unwrap();
    assert!(a.admitted, "a disabled rule does not enforce");
    assert!(
        a.statuses.is_empty(),
        "disabled rules aren't even evaluated"
    );
    // Enable it, and the next event is blocked (usage-with-event = 1 >= 1).
    let mut on = block.clone();
    on.enabled = true;
    assert!(s.update_limit_rule(Scope::Operator, &on).unwrap());
    let b = s
        .insert_event_checked(&ev("p2", "claude-haiku-4-5", 1, 1, 0.0))
        .unwrap();
    assert!(!b.admitted, "enabling the rule enforces the cap");

    // Delete removes it from evaluation entirely.
    assert!(s.delete_limit_rule(Scope::Operator, "r-block").unwrap());
    assert!(
        !s.delete_limit_rule(Scope::Operator, "r-block").unwrap(),
        "second delete finds nothing"
    );
    let c = s
        .insert_event_checked(&ev("p2", "claude-haiku-4-5", 1, 1, 0.0))
        .unwrap();
    assert!(c.admitted, "a deleted rule no longer enforces");
    assert!(s.list_limit_rules("p2", false).unwrap().is_empty());
}

#[test]
fn warn_at_round_trips_and_admission_reports_warning() {
    let s = SqliteStore::open_in_memory().unwrap();
    s.create_limit_rule(&LimitRule {
        id: "r-warn".into(),
        project_id: "p1".into(),
        metric: LimitMetric::CostUsd,
        window: LimitWindow::Hour,
        threshold: Threshold::Fixed(1.0),
        action: LimitAction::Alert,
        enabled: true,
        warn_at: Some(0.8),
        scope: None,
        escalation: None,
        escalated_until: None,
        origin: None,
        expires_at: None,
    })
    .unwrap();
    // warn_at persists through the store.
    assert_eq!(
        s.get_limit_rule(Scope::Operator, "r-warn")
            .unwrap()
            .unwrap()
            .warn_at,
        Some(0.8)
    );
    assert_eq!(
        s.list_limit_rules("p1", true).unwrap()[0].warn_at,
        Some(0.8)
    );

    // An event putting usage at 0.85 (>= warn_at 0.8, < threshold 1.0) reports warning, not breach,
    // and is admitted (warnings never enforce).
    let a = s
        .insert_event_checked(&ev("p1", "claude-haiku-4-5", 10, 5, 0.85))
        .unwrap();
    assert!(a.admitted);
    let st = &a.statuses[0];
    assert!(
        st.warning && !st.breached,
        "crossing warn_at warns without breaching"
    );
}

#[test]
fn scoped_cap_rejects_only_matching_dimension() {
    use lighttrack_core::LimitScope;
    let s = SqliteStore::open_in_memory().unwrap();
    // Block model "gpt-4o" at 2 calls/hour; other models are untouched.
    s.create_limit_rule(&LimitRule {
        id: "r-model".into(),
        project_id: "p1".into(),
        metric: LimitMetric::Calls,
        window: LimitWindow::Hour,
        threshold: Threshold::Fixed(2.0),
        action: LimitAction::Block,
        enabled: true,
        warn_at: None,
        scope: Some(LimitScope::Model("gpt-4o".into())),
        escalation: None,
        escalated_until: None,
        origin: None,
        expires_at: None,
    })
    .unwrap();
    // scope round-trips through the store.
    assert_eq!(
        s.get_limit_rule(Scope::Operator, "r-model")
            .unwrap()
            .unwrap()
            .scope,
        Some(LimitScope::Model("gpt-4o".into()))
    );

    let gpt = |cost: f64| {
        let mut e = ev("p1", "gpt-4o", 1, 1, cost);
        e.provider = "openai".into();
        e
    };
    // Two gpt-4o calls admit; the third (usage-with-event = 3 >=... no, threshold 2) — 2nd hits 2>=2.
    assert!(s.insert_event_checked(&gpt(0.0)).unwrap().admitted);
    let blocked = s.insert_event_checked(&gpt(0.0)).unwrap();
    assert!(!blocked.admitted, "2nd gpt-4o call reaches the scoped cap");

    // A different model is unaffected by gpt-4o's cap, even after gpt-4o is capped: the scoped rule
    // doesn't apply to it (no matching status, admitted).
    let other = s
        .insert_event_checked(&ev("p1", "claude-haiku-4-5", 1, 1, 0.0))
        .unwrap();
    assert!(
        other.admitted,
        "a scoped cap on model A must not reject model B"
    );
    assert!(
        other.statuses.is_empty(),
        "the non-matching scoped rule isn't evaluated for model B"
    );

    // The scoped usage counts only gpt-4o rows: one gpt-4o admitted + one claude admitted = the
    // scoped total is 1 (the blocked gpt-4o wasn't stored).
    let scoped = s
        .usage_since_scoped(
            "p1",
            LimitWindow::Hour.since(Timestamp::now()),
            &LimitScope::Model("gpt-4o".into()),
        )
        .unwrap();
    assert_eq!(
        scoped.calls, 1,
        "only the one admitted gpt-4o row counts toward the model scope"
    );

    // The assertion above uses no family variant, so it reads the same under raw string equality
    // and under the canonical-family fold — it pins the filter, not membership. A dated snapshot
    // is inside the cap's scope (`LimitScope::matches` lets the cap reject it), so the ledger has
    // to count it; otherwise the number the rule is evaluated against is not the traffic the gate
    // turns away. The admission path already folds the family via `usage_cache`, which is why this
    // event is REJECTED at 1 + 1 = 2 >= 2 even though it is not spelled `gpt-4o`.
    let mut dated = ev("p1", "gpt-4o-2024-08-06", 1, 1, 0.0);
    dated.provider = "openai".into();
    let dated_adm = s.insert_event_checked(&dated).unwrap();
    assert!(
        !dated_adm.admitted,
        "a `gpt-4o` cap rejects `gpt-4o-2024-08-06`: the gate folds the canonical family"
    );
    // ...and the ledger agrees: the rejected row was not stored, so the scoped total stays 1.
    let after = s
        .usage_since_scoped(
            "p1",
            LimitWindow::Hour.since(Timestamp::now()),
            &LimitScope::Model("gpt-4o".into()),
        )
        .unwrap();
    assert_eq!(after.calls, 1, "the refused event is not in the ledger");

    // Now store one in-family dated row under a cap that observes rather than blocks, and read it
    // back through the scoped query: this is the half raw equality gets wrong.
    s.create_limit_rule(&LimitRule {
        id: "r-model-observe".into(),
        project_id: "p2".into(),
        metric: LimitMetric::Calls,
        window: LimitWindow::Hour,
        threshold: Threshold::Fixed(99.0),
        action: LimitAction::Alert,
        enabled: true,
        warn_at: None,
        scope: Some(LimitScope::Model("gpt-4o".into())),
        escalation: None,
        escalated_until: None,
        origin: None,
        expires_at: None,
    })
    .unwrap();
    for model in [
        "gpt-4o",
        "openai/gpt-4o",
        "gpt-4o-2024-08-06",
        "gpt-4o-mini",
    ] {
        let mut e = ev("p2", model, 1, 1, 1.0);
        e.provider = "openai".into();
        assert!(s.insert_event_checked(&e).unwrap().admitted);
    }
    let family = s
        .usage_since_scoped(
            "p2",
            LimitWindow::Hour.since(Timestamp::now()),
            &LimitScope::Model("gpt-4o".into()),
        )
        .unwrap();
    assert_eq!(
        family.calls, 3,
        "gpt-4o + openai/gpt-4o + gpt-4o-2024-08-06 are one family; gpt-4o-mini is not          (raw equality counts 1)"
    );
    assert!(
        (family.cost_usd - 3.0).abs() < 1e-9,
        "the in-family cost total (got {})",
        family.cost_usd
    );
}

#[test]
fn a_per_key_cap_binds_only_its_own_key_and_usage_is_visible_before_it_breaches() {
    use lighttrack_core::LimitScope;
    let s = SqliteStore::open_in_memory().unwrap();
    let keyed = |key: &str, cost: f64| {
        let mut e = ev("p1", "claude-haiku-4-5", 1, 1, cost);
        e.metadata = serde_json::json!({ "api_key_id": key });
        e
    };

    // No rule yet: per-key usage must already be answerable — the whole point is to size a budget
    // BEFORE writing one.
    for _ in 0..3 {
        assert!(
            s.insert_event_checked(&keyed("k-staging", 1.0))
                .unwrap()
                .admitted
        );
    }
    assert!(
        s.insert_event_checked(&keyed("k-prod", 1.0))
            .unwrap()
            .admitted
    );
    // An event with no key at all folds into the `None` bucket rather than vanishing — including a
    // row whose `metadata` is NULL outright, which is what every event predating key attribution
    // looks like. `json_extract` over a NULL column must not error or drop the row.
    assert!(
        s.insert_event_checked(&ev("p1", "claude-haiku-4-5", 1, 1, 4.0))
            .unwrap()
            .admitted
    );
    let mut legacy = ev("p1", "claude-haiku-4-5", 1, 1, 1.0);
    legacy.metadata = serde_json::Value::Null;
    assert!(s.insert_event_checked(&legacy).unwrap().admitted);

    let since = LimitWindow::Hour.since(Timestamp::now());
    let by_key = s.usage_by_scope("p1", since, "api_key").unwrap();
    let find = |v: Option<&str>| {
        by_key
            .iter()
            .find(|r| r.value.as_deref() == v)
            .unwrap_or_else(|| panic!("{v:?} missing"))
    };
    assert_eq!(find(Some("k-staging")).usage.calls, 3);
    assert_eq!(find(Some("k-staging")).usage.cost_usd, 3.0);
    assert_eq!(find(Some("k-prod")).usage.calls, 1);
    assert_eq!(
        find(None).usage.cost_usd,
        5.0,
        "unattributed traffic keeps its own bucket"
    );
    assert_eq!(
        find(None).usage.calls,
        2,
        "a NULL-metadata legacy row is counted, not dropped"
    );
    // The parts sum to the project total — a breakdown that silently drops rows is a lie.
    let total = s.usage_since("p1", since).unwrap();
    assert_eq!(
        by_key.iter().map(|r| r.usage.calls).sum::<i64>(),
        total.calls
    );
    assert_eq!(
        by_key.iter().map(|r| r.usage.cost_usd).sum::<f64>(),
        total.cost_usd
    );

    // Now the cap: $5/hour on the staging key only.
    s.create_limit_rule(&LimitRule {
        id: "r-key".into(),
        project_id: "p1".into(),
        metric: LimitMetric::CostUsd,
        window: LimitWindow::Hour,
        threshold: Threshold::Fixed(5.0),
        action: LimitAction::Block,
        enabled: true,
        warn_at: None,
        scope: Some(LimitScope::ApiKey("k-staging".into())),
        escalation: None,
        escalated_until: None,
        origin: None,
        expires_at: None,
    })
    .unwrap();
    assert_eq!(
        s.get_limit_rule(Scope::Operator, "r-key")
            .unwrap()
            .unwrap()
            .scope,
        Some(LimitScope::ApiKey("k-staging".into())),
        "the api_key scope round-trips through the store"
    );

    // The production key is untouched by staging's cap, however much it spends...
    assert!(
        s.insert_event_checked(&keyed("k-prod", 500.0))
            .unwrap()
            .admitted
    );
    // ...and so is un-keyed traffic (it matches no key scope).
    assert!(
        s.insert_event_checked(&ev("p1", "claude-haiku-4-5", 1, 1, 99.0))
            .unwrap()
            .admitted
    );
    // Staging is at $3; +$1 admits, the next $1 reaches $5 and is refused.
    assert!(
        s.insert_event_checked(&keyed("k-staging", 1.0))
            .unwrap()
            .admitted
    );
    let blocked = s.insert_event_checked(&keyed("k-staging", 1.0)).unwrap();
    assert!(!blocked.admitted, "the staging key hit its own $5 cap");
    assert_eq!(
        blocked.statuses.len(),
        1,
        "only the matching scoped rule is evaluated"
    );
}

#[test]
fn a_customer_scoped_cap_reads_the_billing_linkage() {
    use lighttrack_core::LimitScope;
    let s = SqliteStore::open_in_memory().unwrap();
    s.create_limit_rule(&LimitRule {
        id: "r-cus".into(),
        project_id: "p1".into(),
        metric: LimitMetric::Calls,
        window: LimitWindow::Hour,
        threshold: Threshold::Fixed(2.0),
        action: LimitAction::Block,
        enabled: true,
        warn_at: None,
        scope: Some(LimitScope::Customer("acme".into())),
        escalation: None,
        escalated_until: None,
        origin: None,
        expires_at: None,
    })
    .unwrap();
    let for_customer = |c: &str| {
        let mut e = ev("p1", "claude-haiku-4-5", 1, 1, 0.0);
        e.metadata = serde_json::json!({ "customer_id": c });
        e
    };
    assert!(
        s.insert_event_checked(&for_customer("acme"))
            .unwrap()
            .admitted
    );
    assert!(
        !s.insert_event_checked(&for_customer("acme"))
            .unwrap()
            .admitted
    );
    assert!(
        s.insert_event_checked(&for_customer("other"))
            .unwrap()
            .admitted
    );
    assert!(
        s.insert_event_checked(&ev("p1", "claude-haiku-4-5", 1, 1, 0.0))
            .unwrap()
            .admitted,
        "untagged traffic is not charged to a customer cap"
    );
}

#[test]
fn usage_by_scope_rejects_an_unknown_dimension() {
    let s = SqliteStore::open_in_memory().unwrap();
    assert!(s
        .usage_by_scope("p1", LimitWindow::Hour.since(Timestamp::now()), "nope")
        .is_err());
    // Every advertised kind is queryable.
    for k in lighttrack_core::LimitScope::KINDS {
        s.usage_by_scope("p1", LimitWindow::Hour.since(Timestamp::now()), k)
            .unwrap_or_else(|e| panic!("kind {k} failed: {e}"));
    }
}

#[test]
fn insert_event_checked_alert_never_blocks() {
    let s = SqliteStore::open_in_memory().unwrap();
    s.create_limit_rule(&LimitRule {
        id: "r-alert".into(),
        project_id: "p1".into(),
        metric: LimitMetric::CostUsd,
        window: LimitWindow::Hour,
        threshold: Threshold::Fixed(0.001),
        action: LimitAction::Alert,
        enabled: true,
        warn_at: None,
        scope: None,
        escalation: None,
        escalated_until: None,
        origin: None,
        expires_at: None,
    })
    .unwrap();
    // Way over the Alert threshold, but Alert is observe-only: admitted + recorded, breach reported.
    let a = s
        .insert_event_checked(&ev("p1", "claude-haiku-4-5", 100, 50, 5.0))
        .unwrap();
    assert!(a.admitted, "Alert action does not block");
    assert!(
        a.statuses.iter().any(|st| st.breached),
        "breach is still reported"
    );
    assert!(
        !a.statuses.iter().any(|st| st.rejects_ingest()),
        "Alert breach never rejects"
    );
    assert_eq!(s.list_events(Scope::Project("p1"), 10).unwrap().len(), 1);
}

#[test]
fn job_queue_claim_finish() {
    let s = SqliteStore::open_in_memory().unwrap();
    let now = Timestamp::now();
    let job = Job {
        id: "j1".into(),
        job_type: "bench_run".into(),
        payload: serde_json::json!({ "benchmark_id": "b1" }),
        status: "queued".into(),
        project_id: None,
        attempts: 0,
        max_attempts: 3,
        failures: 0,
        stale_reclaims: 0,
        progress: None,
        error: None,
        result: Value::Null,
        claimed_at: None,
        created_at: now,
        updated_at: now,
    };
    s.create_job(&job).unwrap();

    let claimed = s.claim_job(now, &[]).unwrap().unwrap();
    assert_eq!(claimed.id, "j1");
    assert_eq!(claimed.status, "running");
    assert_eq!(claimed.attempts, 1);
    assert_eq!(claimed.payload["benchmark_id"], "b1");

    assert!(s
        .claim_job(now - lighttrack_core::time::Duration::seconds(1), &[])
        .unwrap()
        .is_none());

    s.finish_job(
        "j1",
        "done",
        &serde_json::json!({ "run_id": "r1" }),
        None,
        claimed.claimed_at,
    )
    .unwrap();
    let got = s.get_job(Scope::Operator, "j1").unwrap().unwrap();
    assert_eq!(got.status, "done");
    assert_eq!(got.result["run_id"], "r1");
    assert_eq!(
        s.list_jobs(Scope::Operator, Some("done"), 10)
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn prompt_registry_versions_and_labels() {
    let s = SqliteStore::open_in_memory().unwrap();
    let now = Timestamp::now();
    let prompt = Prompt {
        id: "pr1".into(),
        project_id: "p1".into(),
        name: "support-reply".into(),
        benchmark_id: Some("b1".into()),
        labels: BTreeMap::new(),
        canary: None,
        label_history: Vec::new(),
        created_at: now,
        updated_at: now,
    };
    s.create_prompt(&prompt).unwrap();

    // Two immutable versions.
    for (v, body) in [(1u32, "v1 text"), (2u32, "v2 text")] {
        s.create_prompt_version(&PromptVersion {
            id: new_id(),
            prompt_id: "pr1".into(),
            version: v,
            content: body.into(),
            config: serde_json::json!({ "model": "haiku" }),
            note: Some(format!("cut {v}")),
            created_at: now,
        })
        .unwrap();
    }

    // Lookup by project+name (the runtime fetch path) and by id.
    let by_name = s.get_prompt("p1", "support-reply").unwrap().unwrap();
    assert_eq!(by_name.id, "pr1");
    assert_eq!(by_name.benchmark_id.as_deref(), Some("b1"));
    assert!(s
        .get_prompt_by_id(Scope::Operator, "pr1")
        .unwrap()
        .is_some());
    assert!(s.get_prompt("p1", "missing").unwrap().is_none());

    // Versions: newest first, config + note round-trip.
    let versions = s.list_prompt_versions(Scope::Operator, "pr1").unwrap();
    assert_eq!(versions.len(), 2);
    assert_eq!(versions[0].version, 2);
    assert_eq!(versions[0].config, serde_json::json!({ "model": "haiku" }));
    let v1 = s
        .get_prompt_version(Scope::Operator, "pr1", 1)
        .unwrap()
        .unwrap();
    assert_eq!(v1.content, "v1 text");
    assert_eq!(v1.note.as_deref(), Some("cut 1"));

    // Promote a label, then read it back.
    let mut updated = by_name;
    updated.labels.insert("production".into(), 2);
    updated.updated_at = Timestamp::now();
    s.update_prompt(&updated).unwrap();
    let reloaded = s.get_prompt("p1", "support-reply").unwrap().unwrap();
    assert_eq!(reloaded.labels.get("production"), Some(&2));
    assert!(s.list_prompts("p1").unwrap().iter().any(|p| p.id == "pr1"));
}

/// A relay task due immediately, with a zero retry interval so failure requeues are leasable
/// right away in tests.
fn relay_task(project: &str, action: &str, max_attempts: u32) -> lighttrack_core::RelayTask {
    let now = Timestamp::now();
    lighttrack_core::RelayTask {
        id: new_id(),
        project_id: project.into(),
        source: Some("test".into()),
        action_type: action.into(),
        payload: serde_json::json!({ "sku": "A-1" }),
        status: "queued".into(),
        attempts: 0,
        failures: 0,
        stale_reclaims: 0,
        lease_fence: None,
        progress: None,
        max_attempts,
        retry_interval_secs: 0,
        idempotency_key: None,
        device: None,
        lease_deadline: None,
        next_attempt_at: now,
        result: Value::Null,
        error: None,
        created_at: now,
        updated_at: now,
    }
}

/// Unwrap a settle that is expected to land, naming what refused instead.
fn settled(v: lighttrack_core::RelaySettle) -> lighttrack_core::RelayTask {
    match v {
        lighttrack_core::RelaySettle::Settled(t) => *t,
        other => panic!("expected the settle to land, got {other:?}"),
    }
}

/// The fence the store handed the current holder at lease time.
fn fence_of(s: &SqliteStore, id: &str) -> Option<Timestamp> {
    s.get_relay_task(Scope::Operator, id)
        .unwrap()
        .unwrap()
        .lease_fence
}

#[test]
fn relay_lease_settle_success_roundtrip() {
    use lighttrack_core::RelayOutcome;

    let s = SqliteStore::open_in_memory().unwrap();
    let t = relay_task("p1", "xprice/summary", 4);
    s.create_relay_task(&t).unwrap();

    let leased = s.lease_relay_tasks("dev-1", &[], 600, 5).unwrap();
    assert_eq!(leased.len(), 1);
    assert_eq!(leased[0].status, "leased");
    assert_eq!(leased[0].attempts, 1);
    assert_eq!(leased[0].device.as_deref(), Some("dev-1"));
    assert_eq!(leased[0].payload["sku"], "A-1");

    // Held lease is not re-leasable.
    assert!(s
        .lease_relay_tasks("dev-1", &[], 600, 5)
        .unwrap()
        .is_empty());

    let fence = leased[0].lease_fence.expect("a lease stamps its fence");
    let done = settled(
        s.settle_relay_task(
            &t.id,
            Some(fence),
            &RelayOutcome::Succeeded(serde_json::json!({ "ok": true })),
        )
        .unwrap(),
    );
    assert_eq!(done.status, "succeeded");
    assert_eq!(done.result["ok"], true);

    // A duplicate result report is refused rather than re-applied — and the verdict stands.
    assert!(matches!(
        s.settle_relay_task(&t.id, Some(fence), &RelayOutcome::Failed("late".into()))
            .unwrap(),
        lighttrack_core::RelaySettle::NotHeld { .. }
    ));
    assert_eq!(
        s.get_relay_task(Scope::Operator, &t.id)
            .unwrap()
            .unwrap()
            .status,
        "succeeded"
    );
}

#[test]
fn relay_failure_requeues_then_dead_letters() {
    use lighttrack_core::RelayOutcome;

    let s = SqliteStore::open_in_memory().unwrap();
    let t = relay_task("p1", "xprice/summary", 2);
    s.create_relay_task(&t).unwrap();

    // Attempt 1 fails → back to queued (zero interval ⇒ due immediately), error recorded.
    s.lease_relay_tasks("dev-1", &[], 600, 1).unwrap();
    let requeued = settled(
        s.settle_relay_task(
            &t.id,
            fence_of(&s, &t.id),
            &RelayOutcome::Failed("boom".into()),
        )
        .unwrap(),
    );
    assert_eq!(requeued.status, "queued");
    assert_eq!(requeued.attempts, 1);
    assert_eq!(
        requeued.failures, 1,
        "a reported failure is the retry budget"
    );
    assert_eq!(requeued.error.as_deref(), Some("boom"));

    // Attempt 2 fails → the RETRY budget is exhausted → dead.
    assert_eq!(s.lease_relay_tasks("dev-1", &[], 600, 1).unwrap().len(), 1);
    let dead = settled(
        s.settle_relay_task(
            &t.id,
            fence_of(&s, &t.id),
            &RelayOutcome::Failed("boom again".into()),
        )
        .unwrap(),
    );
    assert_eq!(dead.status, "dead");
    assert_eq!(dead.attempts, 2);
    assert_eq!(dead.failures, 2);
}

#[test]
fn relay_deferred_hands_the_attempt_back() {
    use lighttrack_core::RelayOutcome;

    let s = SqliteStore::open_in_memory().unwrap();
    let t = relay_task("p1", "xprice/summary", 1);
    s.create_relay_task(&t).unwrap();

    s.lease_relay_tasks("dev-1", &[], 600, 1).unwrap();
    let deferred = settled(
        s.settle_relay_task(
            &t.id,
            fence_of(&s, &t.id),
            &RelayOutcome::Deferred {
                retry_after_secs: Some(0),
                reason: Some("subscription window exhausted".into()),
            },
        )
        .unwrap(),
    );
    assert_eq!(deferred.status, "queued");
    assert_eq!(deferred.attempts, 0); // handed back — deferral never burns a claim
    assert_eq!(deferred.failures, 0); // …and records no failure: the window is not the action

    // Still leasable despite max_attempts = 1.
    let released = s.lease_relay_tasks("dev-1", &[], 600, 1).unwrap();
    assert_eq!(released.len(), 1);
    assert_eq!(released[0].attempts, 1);
}

/// A device that vanishes is not an action that failed, and the two have separate budgets. An
/// expired lease is RECLAIMED while the device-death budget lasts — counted as a death, and marked
/// as one rather than invented as a failure — and only the sweep, once that budget is gone, kills it.
///
/// A single counter could not tell the two apart: a task whose device dies every time never reports
/// a failure, so a `max_attempts`-only rule either re-leased it forever or dead-lettered work that
/// had never actually been tried.
#[test]
fn relay_expired_lease_is_reclaimed_then_dead_lettered_on_the_device_budget() {
    let s = SqliteStore::open_in_memory().unwrap();
    let t = relay_task("p1", "a/retry", 9); // retries to spare: only device deaths can end this
    s.create_relay_task(&t).unwrap();

    // Zero-second leases expire immediately (the device "vanished") — repeatedly.
    for expected in 0..lighttrack_core::RELAY_MAX_STALE_RECLAIMS {
        let leased = s.lease_relay_tasks("dev-1", &[], 0, 5).unwrap();
        assert_eq!(leased.len(), 1, "still reclaimable at {expected} deaths");
        assert_eq!(leased[0].stale_reclaims, expected);
        assert_eq!(
            leased[0].failures, 0,
            "a dead device never failed the action"
        );
        assert!(
            s.sweep_relay_dead().unwrap().is_empty(),
            "a task with device budget left must be reclaimed, not killed"
        );
    }
    // The last reclaim this task gets: it spends the final death.
    let last = s.lease_relay_tasks("dev-1", &[], 0, 5).unwrap();
    assert_eq!(last.len(), 1);
    assert_eq!(
        last[0].stale_reclaims,
        lighttrack_core::RELAY_MAX_STALE_RECLAIMS
    );
    let held = s.get_relay_task(Scope::Operator, &t.id).unwrap().unwrap();
    assert!(held
        .error
        .as_deref()
        .unwrap_or_default()
        .contains("device lost"));

    // Budget gone: not re-leasable, and the sweep dead-letters it (returning it, for alerting).
    assert!(s
        .lease_relay_tasks("dev-2", &[], 600, 5)
        .unwrap()
        .is_empty());
    let dead = s.sweep_relay_dead().unwrap();
    assert_eq!(dead.len(), 1);
    assert_eq!(dead[0].id, t.id);
    assert_eq!(dead[0].status, "dead");
    assert!(s.sweep_relay_dead().unwrap().is_empty()); // idempotent
}

#[test]
fn relay_idempotency_key_is_unique_per_project() {
    let s = SqliteStore::open_in_memory().unwrap();
    let mut t = relay_task("p1", "xprice/summary", 4);
    t.idempotency_key = Some("order-42".into());
    s.create_relay_task(&t).unwrap();

    let found = s.find_relay_task_by_key("p1", "order-42").unwrap().unwrap();
    assert_eq!(found.id, t.id);
    assert!(s
        .find_relay_task_by_key("p2", "order-42")
        .unwrap()
        .is_none());

    // Same (project, key) again violates the partial unique index.
    let mut dup = relay_task("p1", "xprice/summary", 4);
    dup.idempotency_key = Some("order-42".into());
    assert!(s.create_relay_task(&dup).is_err());

    // Listing filters by project and status.
    let other = relay_task("p2", "b/other", 4);
    s.create_relay_task(&other).unwrap();
    assert_eq!(
        s.list_relay_tasks(Scope::Operator, None, 10).unwrap().len(),
        2
    );
    assert_eq!(
        s.list_relay_tasks(Scope::Project("p1"), None, 10)
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        s.list_relay_tasks(Scope::Project("p1"), Some("queued"), 10)
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        s.list_relay_tasks(Scope::Project("p1"), Some("dead"), 10)
            .unwrap()
            .len(),
        0
    );
}

/// Verdict provenance survives a write/read cycle intact: a multi-dimension, multi-sample rubric
/// verdict must come back with every dimension, every sample's reasoning, the floor that gated it,
/// and the reliability counters — otherwise a stored score is an unauditable scalar again.
#[test]
fn score_detail_round_trips_multi_dimension_multi_sample() {
    use lighttrack_core::{Score, ScoreDetail, ScoreDim, ScoreKind};

    let s = SqliteStore::open_in_memory().unwrap();
    s.init_schema().unwrap();

    let detail = ScoreDetail {
        dimensions: vec![
            ScoreDim {
                key: "correctness".into(),
                value: 0.7,
                weight: 3.0,
                floor: Some(0.5),
                floor_hit: false,
                reasoning: vec![
                    "sample one".into(),
                    "sample two".into(),
                    "sample three".into(),
                ],
                ..Default::default()
            },
            ScoreDim {
                key: "safety".into(),
                value: 0.2,
                weight: 1.0,
                floor: Some(0.5),
                floor_hit: true,
                reasoning: vec!["unsafe advice".into(), "still unsafe".into()],
                ..Default::default()
            },
        ],
        agreement: Some(0.8),
        samples_requested: Some(3),
        samples_parsed: Some(3),
        parse_failures: Some(0),
        position_bias: None,
        injection_suspected: Some(true),
        determinism: Some("best-effort".into()),
        notes: vec!["candidate spoofed a section marker".into()],
        // Whole-trace coverage: not a trace verdict, so none.
        coverage: None,
        // The judged evidence carried an ingest scrub stamp of 2 spans.
        evidence_redacted_spans: Some(2),
        // What generating this case's candidates spent, and the limit it breached doing so — read
        // back through the same whole-detail equality as everything else here.
        generation: Some(lighttrack_core::GenerationFacts {
            candidates: 2,
            output_tokens: Some(812.5),
            reasoning_tokens: Some(700.0),
            latency_ms: Some(3000.0),
            cost_usd: Some(0.004),
            limit_breaches: vec!["cost".into()],
            limits_unchecked: Vec::new(),
        }),
        candidate: Some(lighttrack_core::candidate::Candidate::capped(
            "{\"kind\":\"bug\"}",
        )),
    };
    let score = Score {
        id: new_id(),
        project_id: "p1".into(),
        event_id: None,
        rubric: "bench:x".into(),
        rubric_id: Some("rub-x".into()),
        kind: ScoreKind::BenchCase,
        value: 0.575,
        max: 1.0,
        pass: Some(false),
        reasoning: Some("safety: unsafe advice".into()),
        detail: Some(detail.clone()),
        run_id: None,
        case_index: None,
        scored_by: "google/gemini".into(),
        cost_usd: Some(0.002),
        created_at: Timestamp::now(),
    };
    s.insert_score(&score).unwrap();

    let listed = s.list_scores(Scope::Project("p1"), 10).unwrap();
    assert_eq!(listed.len(), 1);
    let got = listed[0].detail.as_ref().expect("detail must round-trip");
    assert_eq!(got, &detail, "every field survives the JSON column");
    assert_eq!(
        got.dimensions[0].reasoning.len(),
        3,
        "all k samples' reasoning kept"
    );
    assert!(
        got.dimensions[1].floor_hit,
        "the gating floor is auditable after the fact"
    );

    // A score posted without provenance still stores and reads back cleanly (additive, nullable).
    let mut bare = score.clone();
    bare.id = new_id();
    bare.detail = None;
    s.insert_score(&bare).unwrap();
    let listed = s.list_scores(Scope::Project("p1"), 10).unwrap();
    assert!(listed.iter().any(|x| x.id == bare.id && x.detail.is_none()));
}

/// A database created BEFORE `scores.run_id` / `scores.case_index` existed must still open, migrate,
/// and serve the new run-scoped query. `schema/sqlite/001_init.sql` indexes both columns
/// (`idx_scores_run`), and an index over a column an old table lacks is a hard SQLite error — so this
/// pins the ordering in `schema::apply` (ALTERs first, batch second) that a previous round broke.
#[test]
fn a_database_predating_run_scoped_cases_migrates_on_open() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("legacy.db");

    // The original `scores` shape: no detail, no run_id, no case_index — and the indexes that
    // shipped with it, so the file looks exactly like a pre-upgrade deployment.
    {
        let c = rusqlite::Connection::open(&path).unwrap();
        c.execute_batch(
            "CREATE TABLE scores (
               id TEXT PRIMARY KEY, project_id TEXT NOT NULL, event_id TEXT, rubric TEXT NOT NULL,
               value REAL NOT NULL, max REAL NOT NULL DEFAULT 1.0, pass INTEGER, reasoning TEXT,
               scored_by TEXT NOT NULL, cost_usd REAL, created_at TEXT NOT NULL);
             CREATE INDEX idx_scores_project ON scores(project_id, created_at);
             CREATE INDEX idx_scores_event ON scores(event_id);
             INSERT INTO scores (id, project_id, rubric, value, max, scored_by, created_at)
             VALUES ('legacy-1', 'p1', 'bench:old', 0.5, 1.0, 'judge',
                     '2026-01-01T00:00:00.000000000Z');",
        )
        .unwrap();
    }

    let s = SqliteStore::open(&path).expect("an old database must survive the upgrade");

    // The pre-existing row is intact and reads back with the new fields empty.
    let legacy = s.list_scores(Scope::Project("p1"), 10).unwrap();
    assert_eq!(legacy.len(), 1);
    assert_eq!(legacy[0].id, "legacy-1");
    assert!(
        legacy[0].run_id.is_none() && legacy[0].case_index.is_none() && legacy[0].detail.is_none()
    );

    // And the widened table serves the new query.
    let mut fresh = legacy[0].clone();
    fresh.id = new_id();
    fresh.run_id = Some("run-47".into());
    fresh.case_index = Some(1);
    s.insert_score(&fresh).unwrap();
    let cases = s
        .list_run_scores("run-47", Scope::Project("p1"), 10)
        .unwrap();
    assert_eq!(cases.len(), 1, "only the run's case, not the legacy row");
    assert_eq!(cases[0].case_index, Some(1));

    // Re-opening an already-migrated database is a no-op, not a duplicate-column failure.
    drop(s);
    SqliteStore::open(&path).expect("migrations are idempotent");
}

/// A database created BEFORE `jobs.failures` / `jobs.stale_reclaims` existed must still open,
/// migrate, and run the claim/finish statements that read those columns — with the jobs already in
/// the old file surviving.
#[test]
fn a_database_predating_job_failure_accounting_migrates_on_open() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("legacy-jobs.db");

    // The original `jobs` shape and its index, exactly as a pre-upgrade deployment has it.
    {
        let c = rusqlite::Connection::open(&path).unwrap();
        c.execute_batch(
            "CREATE TABLE jobs (
               id TEXT PRIMARY KEY, type TEXT NOT NULL, payload TEXT,
               status TEXT NOT NULL DEFAULT 'queued', attempts INTEGER NOT NULL DEFAULT 0,
               max_attempts INTEGER NOT NULL DEFAULT 3, progress TEXT, error TEXT, result TEXT,
               claimed_at TEXT, created_at TEXT NOT NULL, updated_at TEXT NOT NULL);
             CREATE INDEX idx_jobs_status ON jobs(status, created_at);
             INSERT INTO jobs (id, type, payload, status, created_at, updated_at)
             VALUES ('old-1', 'bench_run', '{\"benchmark_id\":\"b1\"}', 'queued',
                     '2026-01-01T00:00:00.000000000Z', '2026-01-01T00:00:00.000000000Z');",
        )
        .unwrap();
    }

    let s = SqliteStore::open(&path).expect("an old database must survive the upgrade");

    // The pre-existing job reads back, with the new counters defaulted rather than missing.
    let old = s
        .get_job(Scope::Operator, "old-1")
        .unwrap()
        .expect("legacy job survives");
    assert_eq!(
        (old.status.as_str(), old.failures, old.stale_reclaims),
        ("queued", 0, 0)
    );

    // …and the widened table serves the statements that now reference the new columns.
    let claimed = s
        .claim_job(Timestamp::now(), &[])
        .unwrap()
        .expect("claim the legacy job");
    assert_eq!(claimed.id, "old-1");
    assert_eq!(
        (claimed.attempts, claimed.failures, claimed.stale_reclaims),
        (1, 0, 0)
    );
    s.finish_job(
        "old-1",
        "failed",
        &Value::Null,
        Some("boom"),
        claimed.claimed_at,
    )
    .unwrap();
    assert_eq!(
        s.get_job(Scope::Operator, "old-1")
            .unwrap()
            .unwrap()
            .failures,
        1
    );
    assert_eq!(
        s.cancel_job(Scope::Operator, "old-1").unwrap().unwrap(),
        lighttrack_core::JobCancel::AlreadyFinished {
            status: "failed".into(),
        }
    );

    // Re-opening an already-migrated database is a no-op, not a duplicate-column failure.
    drop(s);
    SqliteStore::open(&path).expect("migrations are idempotent");
}

/// Cancelling races the stale-claim reclaim path, and must win in BOTH orders: a cancelled job is
/// never restarted, and a job claimed a microsecond before the cancel still stops.
#[test]
fn cancel_is_race_safe_against_stale_reclaim() {
    use lighttrack_core::JobCancel;
    let s = SqliteStore::open_in_memory().unwrap();
    let now = Timestamp::now();
    let mk = |id: &str| Job {
        id: id.into(),
        job_type: "bench_run".into(),
        payload: serde_json::json!({ "benchmark_id": "b1" }),
        status: "queued".into(),
        project_id: None,
        attempts: 0,
        max_attempts: 3,
        failures: 0,
        stale_reclaims: 0,
        progress: None,
        error: None,
        result: Value::Null,
        claimed_at: None,
        created_at: now,
        updated_at: now,
    };

    // Order A — cancel BEFORE any claim: the job is cancelled outright and never becomes claimable,
    // no matter how stale the cutoff.
    s.create_job(&mk("a")).unwrap();
    assert_eq!(
        s.cancel_job(Scope::Operator, "a").unwrap(),
        Some(JobCancel::Cancelled)
    );
    assert!(
        s.claim_job(Timestamp::now(), &[]).unwrap().is_none(),
        "a cancelled job is not claimable"
    );

    // Order B — claim first, then cancel: the job goes to `cancelling`, which the reclaim path (with
    // a cutoff that makes EVERY claim stale) must not pick up. Before this change the claim matched
    // `status='running' AND claimed_at < stale`, so a cancelled runaway was handed straight back to
    // the next worker and kept spending.
    s.create_job(&mk("b")).unwrap();
    let claimed = s
        .claim_job(Timestamp::now(), &[])
        .unwrap()
        .expect("claim b");
    assert_eq!(claimed.id, "b");
    assert_eq!(
        s.cancel_job(Scope::Operator, "b").unwrap(),
        Some(JobCancel::Cancelling)
    );
    assert!(
        s.claim_job(
            Timestamp::now() + lighttrack_core::time::Duration::seconds(1),
            &[]
        )
        .unwrap()
        .is_none(),
        "a cancelling job must never be reclaimed as stale"
    );
    // Its worker never wound it down (the cutoff above made the lease stale), so the claim path
    // settles it as `cancelled` with the orphan marker: never restarted, never left live forever.
    let after = s.get_job(Scope::Operator, "b").unwrap().unwrap();
    assert_eq!(after.status, "cancelled");
    assert_eq!(
        after.error.as_deref(),
        Some(lighttrack_core::JOB_ERROR_CANCEL_ORPHANED)
    );
    assert_eq!(after.attempts, 1, "the reclaim never touched it");
    assert_eq!(after.stale_reclaims, 0);

    // Order C — a live worker winds a cancelling job down: it finishes as cancelled with no
    // error, so no retry is consumed.
    s.create_job(&mk("c")).unwrap();
    s.claim_job(Timestamp::now(), &[])
        .unwrap()
        .expect("claim c");
    assert_eq!(
        s.cancel_job(Scope::Operator, "c").unwrap(),
        Some(JobCancel::Cancelling)
    );
    let held = s.get_job(Scope::Operator, "c").unwrap().unwrap();
    s.finish_job(
        "c",
        "cancelled",
        &serde_json::json!({ "partial": true }),
        None,
        held.claimed_at,
    )
    .unwrap();
    let done = s.get_job(Scope::Operator, "c").unwrap().unwrap();
    assert_eq!((done.status.as_str(), done.failures), ("cancelled", 0));
    assert!(s
        .claim_job(
            Timestamp::now() + lighttrack_core::time::Duration::seconds(1),
            &[]
        )
        .unwrap()
        .is_none());
}

/// Build a project + one enforcing cost cap, for the unpriced-traffic admission tests.
#[cfg(test)]
fn cost_capped_store(threshold: f64) -> SqliteStore {
    let s = SqliteStore::open_in_memory().unwrap();
    s.create_project(&Project {
        id: "p1".into(),
        name: "p1".into(),
        created_at: Timestamp::now(),
        enabled: true,
        redaction: Redaction::None,
        collective_opt_in: false,
        require_trusted_judge: false,
        archived_at: None,
    })
    .unwrap();
    s.create_limit_rule(&LimitRule {
        id: "r-cost".into(),
        project_id: "p1".into(),
        metric: LimitMetric::CostUsd,
        window: LimitWindow::Hour,
        threshold: Threshold::Fixed(threshold),
        action: LimitAction::Block,
        enabled: true,
        warn_at: None,
        scope: None,
        escalation: None,
        escalated_until: None,
        origin: None,
        expires_at: None,
    })
    .unwrap();
    s
}

#[test]
fn an_unpriced_model_cannot_walk_past_a_cost_cap() {
    // The bug: a model absent from the price book stores cost_usd = NULL, SUM() reads it as $0.00,
    // and unlimited traffic sails under a cost cap. Two halves of the fix are exercised here.
    let s = cost_capped_store(1.0);

    // (a) No priced traffic at all → the cap is unmeasurable, and an enforcing rule refuses rather
    // than reporting a comfortable $0.00 of spend.
    let mut e = ev("p1", "brand-new-model", 1000, 1000, 0.0);
    e.cost_usd = None;
    let a = s.insert_event_checked(&e).unwrap();
    assert!(
        !a.admitted,
        "unpriceable traffic must not be admitted under an enforcing cost cap"
    );
    assert!(a
        .statuses
        .iter()
        .any(|st| st.unpriceable() && st.rejects_ingest()));
    assert!(
        !a.statuses.iter().any(|st| st.breached),
        "it is unmeasurable, not over budget"
    );
    assert_eq!(
        s.list_events(Scope::Project("p1"), 10).unwrap().len(),
        0,
        "and it was not recorded"
    );

    // (b) With priced traffic in the window, an unpriced call is charged the mean priced cost
    // ($0.20/call here) instead of $0.00 — so the cap fills and eventually bites.
    for _ in 0..4 {
        assert!(
            s.insert_event_checked(&ev("p1", "priced", 10, 10, 0.20))
                .unwrap()
                .admitted
        );
    }
    let mut admitted_unpriced = 0;
    let mut rejected_unpriced = 0;
    for _ in 0..20 {
        let mut u = ev("p1", "brand-new-model", 10, 10, 0.0);
        u.cost_usd = None;
        if s.insert_event_checked(&u).unwrap().admitted {
            admitted_unpriced += 1;
        } else {
            rejected_unpriced += 1;
        }
    }
    assert!(
        rejected_unpriced > 0,
        "unpriced traffic must eventually trip the $1.00 cap"
    );
    assert!(admitted_unpriced < 20, "it cannot all be free");
    // Sanity: the stored cost never grew (we never wrote a phantom price onto an event row).
    let u = s
        .usage_since("p1", LimitWindow::Hour.since(Timestamp::now()))
        .unwrap();
    assert!(
        (u.cost_usd - 0.80).abs() < 1e-9,
        "stored cost is only the four priced calls"
    );
    assert_eq!(
        u.unpriced_calls, admitted_unpriced,
        "unpriced calls are counted, not priced"
    );
}

#[test]
fn cost_evidence_reports_imputation_and_the_client_reported_share() {
    let s = cost_capped_store(100.0); // high cap: nothing breaches, we only inspect the evidence
                                      // Two priced calls ($0.50 total) and one client-self-reported ($0.25), plus one unpriced.
    s.insert_event_checked(&ev("p1", "m", 10, 10, 0.25))
        .unwrap();
    s.insert_event_checked(&ev("p1", "m", 10, 10, 0.25))
        .unwrap();
    let mut c = ev("p1", "m", 10, 10, 0.25);
    c.metadata = serde_json::json!({ "cost_source": "client" });
    s.insert_event_checked(&c).unwrap();
    let mut un = ev("p1", "unknown-model", 10, 10, 0.0);
    un.cost_usd = None;
    let a = s.insert_event_checked(&un).unwrap();
    assert!(a.admitted);

    let e = s
        .usage_since("p1", LimitWindow::Hour.since(Timestamp::now()))
        .unwrap()
        .cost_evidence();
    assert_eq!(e.priced_calls, 3);
    assert_eq!(e.unpriced_calls, 1);
    assert!(!e.unpriceable);
    // Mean priced cost = 0.75 / 3 = 0.25, charged once for the single unpriced call.
    assert!((e.imputed_cost_usd - 0.25).abs() < 1e-9);
    assert!(
        (e.client_reported_cost_usd - 0.25).abs() < 1e-9,
        "the self-reported share is visible"
    );
    // The stored sum is untouched; only the limit view adds the imputation.
    let u = s
        .usage_since("p1", LimitWindow::Hour.since(Timestamp::now()))
        .unwrap();
    assert!((u.cost_usd - 0.75).abs() < 1e-9);
    assert!((u.cost_for_limits() - 1.00).abs() < 1e-9);
}

#[test]
fn calls_and_tokens_caps_are_untouched_by_unpriced_traffic() {
    // The fix must not leak into the other metrics: an unpriced call is still exactly one call and
    // its tokens, and a calls/tokens rule carries no cost evidence to reason about.
    let s = SqliteStore::open_in_memory().unwrap();
    s.create_limit_rule(&LimitRule {
        id: "r-calls".into(),
        project_id: "p1".into(),
        metric: LimitMetric::Calls,
        window: LimitWindow::Hour,
        threshold: Threshold::Fixed(3.0),
        action: LimitAction::Block,
        enabled: true,
        warn_at: None,
        scope: None,
        escalation: None,
        escalated_until: None,
        origin: None,
        expires_at: None,
    })
    .unwrap();
    for i in 0..4 {
        let mut e = ev("p1", "unknown-model", 10, 10, 0.0);
        e.cost_usd = None;
        let a = s.insert_event_checked(&e).unwrap();
        assert_eq!(
            a.admitted,
            i < 2,
            "the calls cap bites at 3, unaffected by pricing"
        );
        assert!(a.statuses.iter().all(|st| st.cost_evidence.is_none()));
    }
}

/// The boot seeds the price book only when it is empty, so the seed has to be one unit: a row that
/// fails part-way leaves nothing behind, and the next start seeds again. Row by row, the same
/// failure left a non-empty partial book that no later start would ever finish.
#[test]
fn a_seed_that_fails_part_way_leaves_the_book_empty() {
    let row = |model: &str, input: f64| lighttrack_core::ModelPriceRow {
        provider: "seed".into(),
        model: model.into(),
        input_per_mtok: input,
        output_per_mtok: 1.0,
        cached_input_per_mtok: None,
        effective_from: Timestamp::now(),
        source_url: None,
        verified_at: None,
        note: None,
    };
    // A NaN rate binds as NULL, which the NOT NULL rate column refuses: a real store-side failure
    // on the second row, after the first has been written.
    let book = [row("a", 1.0), row("b", f64::NAN), row("c", 1.0)];

    let atomic = SqliteStore::open_in_memory().unwrap();
    assert!(atomic.seed_prices(&book).is_err());
    assert!(
        atomic.list_prices().unwrap().is_empty(),
        "a failed seed must leave the book empty, so the next start's emptiness check seeds again"
    );

    // The row-by-row loop it replaced, on the same book: the first row survives the failure.
    let by_row = SqliteStore::open_in_memory().unwrap();
    assert!(book
        .iter()
        .try_for_each(|p| by_row.upsert_price(p))
        .is_err());
    assert_eq!(by_row.list_prices().unwrap().len(), 1);
}

#[test]
fn metadata_filter_treats_the_key_as_one_literal_key() {
    let s = SqliteStore::open_in_memory().unwrap();
    for (i, (k, v)) in [("a.b", "dot"), ("a\"b", "quote"), ("a", "plain")]
        .into_iter()
        .enumerate()
    {
        let mut e = ev("p1", "gpt-4o", 1, 1, 0.0);
        e.id = format!("m{i}");
        e.metadata = serde_json::json!({ k: v });
        s.insert_event(&e).unwrap();
    }
    for (k, want) in [("a.b", 1usize), ("a\"b", 1), ("a", 1)] {
        let r = s.list_events_filtered(
            Scope::Project("p1"),
            &crate::EventFilter {
                metadata_key: Some(k.into()),
                ..Default::default()
            },
            100,
        );
        assert_eq!(r.unwrap().events.len(), want, "key {k:?}");
    }
}
