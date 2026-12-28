//! `list_unscored_events` must filter *before* it limits: "the newest N events are all scored" is not
//! "there is nothing left to score". The online scorer reads an empty list as done, so a backend that
//! reads the newest page and drops the scored ones afterwards strands every older unscored event.

use lighttrack_core::time::{Duration, Timestamp};
use serde_json::json;

use lighttrack_core::{new_id, Score, ScoreKind};

use super::fixtures::sample_event;
use crate::{Result, Scope, Store};

fn score_for(pid: &str, event_id: &str) -> Score {
    Score {
        id: new_id(),
        project_id: pid.into(),
        event_id: Some(event_id.into()),
        rubric: "correctness".into(),
        rubric_id: None,
        kind: ScoreKind::Rubric,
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
    }
}

pub(super) fn unscored_beyond_the_newest_page(store: &dyn Store) -> Result<()> {
    let pid = &new_id();
    let now = Timestamp::now();
    let mut older = Vec::new();
    for (i, tag) in ["canary", "stable", "stable"].iter().enumerate() {
        let mut e = sample_event(pid, "claude-haiku-4-5", 1, 1, 0.0);
        e.ts = now - Duration::hours(10 + i as i64);
        e.received_at = e.ts;
        e.metadata = json!({ "prompt": tag });
        store.insert_event(&e)?;
        older.push(e.id);
    }
    // Five newer events, all scored: more than the limit asked for below.
    for i in 0..5 {
        let mut e = sample_event(pid, "claude-haiku-4-5", 1, 1, 0.0);
        e.ts = now - Duration::hours(1) - Duration::minutes(i);
        e.received_at = e.ts;
        e.metadata = json!({ "prompt": "stable" });
        store.insert_event(&e)?;
        store.insert_score(&score_for(pid, &e.id))?;
    }

    let got = store.list_unscored_events(Scope::Project(pid), None, 3)?;
    let ids: Vec<&str> = got.iter().map(|e| e.id.as_str()).collect();
    assert_eq!(
        ids,
        older.iter().map(String::as_str).collect::<Vec<_>>(),
        "the older unscored events are returned newest-first although the newest 5 are scored"
    );
    let got = store.list_unscored_events(Scope::Project(pid), None, 2)?;
    assert_eq!(got.len(), 2, "limit counts unscored events: {got:?}");
    let canary = store.list_unscored_events(Scope::Project(pid), Some("canary"), 3)?;
    assert_eq!(
        canary.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(),
        vec![older[0].as_str()],
        "the prompt tag narrows the work list"
    );
    Ok(())
}
