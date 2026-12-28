//! `failures propose` against the stub: what it reads, when it stops, what it posts.

use lighttrack_core::{FailureTaxonomy, TaxonomyStatus};
use serde_json::{json, Value};

use super::propose::{run, ProposeArgs};
use super::testkit::{list, trace, Rig, World, MODEL};

fn args<'a>() -> ProposeArgs<'a> {
    ProposeArgs {
        project: "p",
        name: "main",
        max_traces: 40,
        random_share: 0.3,
        saturate_after: 15,
        model: MODEL,
        from_file: None,
        out: None,
        plan: false,
    }
}

fn propose(r: &Rig, a: &ProposeArgs) -> anyhow::Result<Option<FailureTaxonomy>> {
    run(&r.cli, &r.http, &r.engine, &r.dir.0, a)
}

fn stage(prompt: &str) -> &'static str {
    if prompt.contains("The NOTES block") {
        "group"
    } else if prompt.contains("\"merges\"") {
        "merge"
    } else {
        "note"
    }
}

/// A model that says a run went wrong when it contains `BAD-<kind>`, and names one mode per kind.
/// It also cites a note it was never shown and names a mode nothing supports.
fn model(prompt: &str) -> (u16, String) {
    let kinds = ["alpha", "beta"];
    let out = match stage(prompt) {
        "note" => {
            let kind = kinds.iter().find(|k| prompt.contains(&format!("BAD-{k}")));
            json!({ "went_wrong": kind.is_some(),
                "note": kind.map_or("nothing".into(), |k| format!("kind {k}")) })
        }
        "group" => {
            let mut assignments = vec![json!({ "note": 9999, "mode": "alpha" })];
            for line in prompt.lines().filter(|l| l.starts_with("[note ")) {
                let n: u32 = line[6..line.find(']').unwrap()].parse().unwrap();
                let kind = line.rsplit(' ').next().unwrap();
                assignments.push(json!({ "note": n, "mode": kind }));
            }
            let new: Vec<Value> = kinds
                .iter()
                .chain(&["ghost"])
                .map(|k| json!({ "key": k, "title": k, "definition": "d", "exclusions": [] }))
                .collect();
            json!({ "assignments": assignments, "new_modes": new })
        }
        _ => json!({ "modes": kinds.iter().map(|k| json!({
            "key": k, "title": k, "definition": "final", "exclusions": ["not it"], "merges": [k],
        })).collect::<Vec<_>>() }),
    };
    (200, out.to_string())
}

/// Forty settled traces: every fourth failed a verdict, in one of two ways.
fn world() -> World {
    let mut w = World::new(model);
    w.traces = (0..40)
        .map(|i| match i % 4 {
            0 if i % 8 == 0 => trace(&format!("t{i}"), Some("BAD-alpha"), Some(false)),
            0 => trace(&format!("t{i}"), Some("BAD-beta"), Some(false)),
            _ => trace(&format!("t{i}"), Some("all good"), Some(true)),
        })
        .collect();
    w
}

/// `n` lines of a trace file; `said(i)` is what trace `i` holds.
fn file(r: &Rig, n: usize, said: impl Fn(usize) -> String) -> String {
    let path = r.dir.file("traces.jsonl");
    let lines: String = (0..n)
        .map(|i| json!({ "trace_id": format!("t{i}"), "text": said(i) }).to_string() + "\n")
        .collect();
    std::fs::write(&path, lines).expect("write traces");
    path
}

#[test]
fn it_posts_one_draft_whose_examples_are_traces_it_read() {
    let mut w = world();
    w.lists = vec![list("tax-1", "frozen", &["old"])];
    let r = Rig::new("propose-draft", "0", w);
    let draft = propose(&r, &args()).expect("propose").expect("a draft");
    assert_eq!((draft.version, draft.status), (2, TaxonomyStatus::Draft));

    let posts = r.posts();
    assert_eq!(
        posts.len(),
        1,
        "one draft; nothing frozen or edited: {posts:?}"
    );
    let (path, body) = &posts[0];
    assert_eq!(path, "/v1/failure-taxonomies");
    assert_eq!(body["status"], "draft");
    assert_eq!(
        (&body["project_id"], &body["name"]),
        (&json!("p"), &json!("main"))
    );
    assert_eq!(body["proposed_by"], MODEL);
    let modes = body["modes"].as_array().expect("modes");
    assert_eq!(modes.len(), 2, "the unsupported 'ghost' is gone: {modes:?}");
    for m in modes {
        assert_eq!(m["exclusions"], json!(["not it"]));
        let ids = m["example_trace_ids"].as_array().expect("examples");
        assert!(!ids.is_empty());
        for id in ids {
            let n: usize = id.as_str().unwrap()[1..].parse().unwrap();
            assert_eq!(n % 4, 0, "{id} did not go wrong, or was never read");
        }
    }
    let (read, last) = (&body["traces_read"], &body["last_new_mode_at"]);
    assert!(last.as_u64().unwrap() <= read.as_u64().unwrap());
}

#[test]
fn it_stops_once_enough_traces_in_a_row_add_nothing() {
    let r = Rig::new("propose-saturate", "0", World::new(model));
    let path = file(&r, 100, |_| "BAD-alpha".into());
    let out = r.dir.file("draft.json");
    let a = ProposeArgs {
        from_file: Some(&path),
        out: Some(&out),
        max_traces: 100,
        saturate_after: 7,
        ..args()
    };
    let draft = propose(&r, &a).expect("propose").expect("a draft");
    // The first trace names the only mode. Batches are never longer than the streak looked for,
    // so the first batch leaves a streak of six and the second ends it.
    assert_eq!(draft.last_new_mode_at, Some(1));
    assert_eq!(draft.traces_read, 14);
    // Offline: the model was asked, the API was not.
    assert_eq!(r.with(|w| w.requests.clone()), []);
    let on_disk: FailureTaxonomy =
        serde_json::from_str(&std::fs::read_to_string(&out).expect("draft file")).expect("json");
    assert_eq!(on_disk, draft);
}

#[test]
fn a_run_that_dies_goes_on_without_asking_anything_twice() {
    let r = Rig::new("propose-resume", "0", world());
    r.with(|w| {
        let left = std::sync::atomic::AtomicUsize::new(13);
        w.model = Box::new(move |p| {
            use std::sync::atomic::Ordering::Relaxed;
            if left
                .fetch_update(Relaxed, Relaxed, |n| n.checked_sub(1))
                .is_err()
            {
                return (401, String::new());
            }
            model(p)
        });
    });
    let e = propose(&r, &args())
        .expect_err("the key stops working")
        .to_string();
    assert!(e.contains("cannot be used"), "{e}");
    assert!(r.posts().is_empty());
    let refused = r.with(|w| {
        w.model = Box::new(model);
        // Traffic that settled in between must not change what the resumed run reads.
        w.traces
            .insert(0, trace("late", Some("BAD-alpha"), Some(false)));
        std::mem::take(&mut w.prompts).len() - 13
    });
    assert!(refused <= 2, "only the calls in flight met the dead key");

    // What a run nobody stopped would have asked, in all.
    let whole = Rig::whole_run_calls(world(), &r);
    propose(&r, &args()).expect("resumed").expect("a draft");
    assert_eq!(
        r.calls(),
        whole - 13,
        "the 13 finished answers were not bought again"
    );
}

impl Rig {
    /// Model calls an uninterrupted `propose` over `w` makes, using `r`'s stub.
    fn whole_run_calls(w: World, r: &Rig) -> usize {
        let paused = r.with(|now| std::mem::replace(now, w));
        let state = super::testkit::TempDir::new("propose-whole");
        run(&r.cli, &r.http, &r.engine, &state.0, &args()).expect("whole run");
        r.with(|now| std::mem::replace(now, paused)).prompts.len()
    }
}

#[test]
fn a_draft_the_api_refused_is_posted_later_for_free() {
    let r = Rig::new("propose-post", "0", world());
    r.with(|w| w.write_status = 503);
    let e = format!("{:#}", propose(&r, &args()).expect_err("not stored"));
    assert!(
        e.contains("every answer is saved") && e.contains("503"),
        "{e}"
    );
    let calls = r.calls();
    r.with(|w| w.write_status = 200);
    propose(&r, &args()).expect("second run").expect("a draft");
    assert_eq!(r.calls(), calls, "no model call the second time");
    assert_eq!(r.posts().len(), 1);
}

#[test]
fn the_ceiling_stops_the_run_with_no_draft_and_the_next_run_pays_only_for_the_rest() {
    // Each call really costs $5, far more than its text suggests, so only the live ledger can
    // see the ceiling coming.
    let mut w = world();
    w.tokens = 5_000;
    let mut r = Rig::new("propose-ceiling", "12", w);
    let e = propose(&r, &args()).expect_err("halted").to_string();
    assert!(e.contains("stopped at --max-cost $12.00"), "{e}");
    let first = r.calls();
    assert!(
        (3..=4).contains(&first),
        "at most one call per job past the ceiling: {first}"
    );
    assert!(r.posts().is_empty(), "no draft from a half-read list");

    let whole = Rig::whole_run_calls(world(), &r);
    r.cli.max_cost = 0.0;
    propose(&r, &args()).expect("second run").expect("a draft");
    assert_eq!(r.calls(), whole);
}

#[test]
fn an_unusable_note_is_repaired_once_then_reported_and_not_counted_as_read() {
    let mut w = world();
    w.model = Box::new(|p| {
        if stage(p) == "note" && p.contains("BAD-beta") {
            return (200, "I would rather not say.".into());
        }
        model(p)
    });
    let r = Rig::new("propose-malformed", "0", w);
    let a = ProposeArgs {
        saturate_after: 100,
        ..args()
    };
    let draft = propose(&r, &a).expect("propose").expect("a draft");
    let asked = r.with(|w| w.prompts.iter().filter(|p| p.contains("BAD-beta")).count());
    assert_eq!(asked, 10, "five traces, each asked once and repaired once");
    assert_eq!(draft.modes.len(), 1);
    let clean = r.with(|w| {
        w.prompts
            .iter()
            .filter(|p| stage(p) == "note" && !p.contains("BAD-beta"))
            .count()
    });
    assert_eq!(
        draft.traces_read as usize, clean,
        "unread traces are not counted as read"
    );
}

#[test]
fn a_plan_asks_nothing_and_an_empty_project_says_so() {
    let r = Rig::new("propose-plan", "0", world());
    let a = ProposeArgs {
        plan: true,
        ..args()
    };
    assert!(propose(&r, &a).expect("plan").is_none());
    assert_eq!((r.calls(), r.posts().len()), (0, 0));
    r.with(|w| w.traces = vec![trace("t", None, None)]);
    assert!(propose(&r, &args()).expect("no text").is_none());
    assert_eq!(r.calls(), 0);
}

#[test]
fn traces_nobody_could_read_are_not_reported_as_fine() {
    let mut w = World::new(|_| (200, "no idea".into()));
    w.traces = vec![trace("a", Some("x"), None), trace("b", Some("y"), None)];
    let r = Rig::new("propose-unread", "0", w);
    let a = ProposeArgs {
        random_share: 1.0,
        ..args()
    };
    let e = propose(&r, &a).expect_err("nothing was read").to_string();
    assert!(e.contains("none of the 2 trace(s)"), "{e}");
}

/// Notes that fit nowhere mean the grouping failed, not that the traces were fine; and the useless
/// answer is not kept, so the same command can succeed later.
#[test]
fn failures_nobody_could_group_are_an_error_and_are_asked_again() {
    let mut w = world();
    w.model = Box::new(|p| match stage(p) {
        "group" => (200, r#"{"assignments": [], "new_modes": []}"#.into()),
        _ => model(p),
    });
    let r = Rig::new("propose-ungrouped", "0", w);
    let e = propose(&r, &args()).expect_err("ungrouped").to_string();
    assert!(e.contains("could not be grouped"), "{e}");
    r.with(|w| w.model = Box::new(model));
    let draft = propose(&r, &args()).expect("second run").expect("a draft");
    assert_eq!(draft.modes.len(), 2);
}
