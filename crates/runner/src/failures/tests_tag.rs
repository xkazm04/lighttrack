//! `failures tag` against the stub: which list, which traces, and what is stored.

use serde_json::{json, Value};

use super::tag::{run, TagArgs, TagStats};
use super::testkit::{list, trace, Rig, World, MODEL};

fn args<'a>() -> TagArgs<'a> {
    TagArgs {
        project: "p",
        taxonomy: None,
        model: MODEL,
        limit: 100,
        files: None,
        plan: false,
    }
}

fn tag(r: &Rig, a: &TagArgs) -> anyhow::Result<TagStats> {
    run(&r.cli, &r.http, &r.engine, &r.dir.0, a)
}

/// Tags by what the trace says; `SCRAMBLE` gets prose no repair can read.
fn model(prompt: &str) -> (u16, String) {
    let row = |k: &str, step: u32| json!({ "key": k, "score": 0.8, "evidence_step": step });
    let answer = |o: &str, m: Vec<Value>| json!({ "outcome": o, "modes": m }).to_string();
    let out = if prompt.contains("SCRAMBLE") {
        "no idea".into()
    } else if prompt.contains("BAD-alpha") {
        answer("modes", vec![row("alpha", 2), row("made-up", 1)])
    } else if prompt.contains("BAD-other") {
        answer("none_fit", vec![])
    } else {
        answer("no_failure", vec![])
    };
    (200, out)
}

fn world() -> World {
    let mut w = World::new(model);
    w.lists = vec![list("tax-1", "frozen", &["alpha", "beta"])];
    w.traces = vec![
        trace("t-alpha", Some("BAD-alpha"), None),
        trace("t-other", Some("BAD-other"), None),
        trace("t-clean", Some("fine"), None),
        trace("t-scramble", Some("SCRAMBLE"), None),
        trace("t-empty", None, None),
    ];
    w
}

/// Every annotation posted, across all posts.
fn stored(r: &Rig) -> Vec<Value> {
    let rows = r.posts().into_iter().flat_map(|(path, body)| {
        assert_eq!(path, "/v1/trace-annotations");
        body.as_array().expect("an array").clone()
    });
    rows.collect()
}

#[test]
fn a_draft_is_refused_with_how_to_freeze_it_and_nothing_is_asked() {
    let mut w = world();
    w.lists = vec![list("tax-9", "draft", &["alpha"])];
    let r = Rig::new("tag-draft", "0", w);
    for id in [None, Some("tax-9")] {
        let a = TagArgs {
            taxonomy: id,
            ..args()
        };
        let e = tag(&r, &a).expect_err("a draft").to_string();
        assert!(
            e.contains("is a draft") && e.contains("lt failures freeze tax-9"),
            "{e}"
        );
    }
    r.with(|w| w.lists.clear());
    let e = tag(&r, &args()).expect_err("no list").to_string();
    assert!(e.contains("failures propose"), "{e}");
    assert_eq!((r.calls(), r.posts().len()), (0, 0));
}

#[test]
fn each_trace_is_stored_as_what_it_is_and_an_unusable_answer_is_never_clean() {
    let r = Rig::new("tag-online", "0", world());
    let s = tag(&r, &args()).expect("tag");
    assert_eq!((s.tagged, s.with_modes, s.none_fit, s.clean), (3, 1, 1, 1));
    assert_eq!(
        (s.failed.as_slice(), s.unknown_keys),
        (&["t-scramble".to_string()][..], 1)
    );

    let rows = stored(&r);
    assert_eq!(rows.len(), 3, "the unusable one is absent: {rows:?}");
    let row = |id: &str| rows.iter().find(|r| r["trace_id"] == id).expect("row");
    assert_eq!(
        row("t-alpha")["modes"],
        json!([{ "key": "alpha", "score": 0.8, "evidence_span_id": "t-alpha-s2" }])
    );
    assert_eq!(row("t-other")["none_fit"], true);
    assert_eq!(
        (&row("t-clean")["none_fit"], &row("t-clean")["modes"]),
        (&json!(false), &json!([]))
    );
    for r in &rows {
        assert_eq!(
            (&r["taxonomy_id"], &r["annotator"]),
            (&json!("tax-1"), &json!(MODEL))
        );
        assert_eq!(r["project_id"], "p");
        assert!((r["cost_usd"].as_f64().unwrap() - 0.1).abs() < 1e-9);
        assert!(r.get("id").is_none(), "the server assigns it");
    }
    r.with(|w| {
        let scrambled = w.prompts.iter().filter(|p| p.contains("SCRAMBLE")).count();
        assert_eq!(scrambled, 2, "one repair attempt, then it is reported");
        assert!(w.prompts.iter().all(|p| p.contains("not this: never beta")));
    });
}

#[test]
fn a_tagged_trace_is_skipped_until_it_changes() {
    let r = Rig::new("tag-skip", "0", world());
    tag(&r, &args()).expect("first");
    let rows = stored(&r);
    r.with(|w| {
        w.annotations = rows
            .into_iter()
            .map(|mut r| {
                r["created_at"] = json!("2026-01-02T00:00:00Z");
                r
            })
            .collect();
        w.traces.retain(|t| t["trace_id"] != "t-scramble");
        w.traces[2] = trace("t-clean", Some("BAD-other"), None);
        w.prompts.clear();
        w.posts.clear();
    });
    let s = tag(&r, &args()).expect("second");
    assert_eq!((s.tagged, s.none_fit, r.calls()), (1, 1, 1));
    assert_eq!(stored(&r)[0]["trace_id"], "t-clean");
}

#[test]
fn answers_the_api_would_not_take_are_stored_later_for_free() {
    let mut w = world();
    w.traces.retain(|t| t["trace_id"] != "t-scramble");
    let r = Rig::new("tag-post", "0", w);
    r.with(|w| w.write_status = 503);
    let e = format!("{:#}", tag(&r, &args()).expect_err("not stored"));
    assert!(e.contains("they are saved") && e.contains("503"), "{e}");
    let calls = r.calls();
    r.with(|w| w.write_status = 200);
    assert_eq!(tag(&r, &args()).expect("second").tagged, 3);
    assert_eq!(r.calls(), calls);
}

#[test]
fn the_ceiling_refuses_a_big_estimate_and_stops_a_run_that_outgrows_a_small_one() {
    let mut w = world();
    w.traces = (0..10)
        .map(|i| trace(&format!("t{i}"), Some("fine"), None))
        .collect();
    w.tokens = 5_000;
    let mut r = Rig::new("tag-ceiling", "0.5", w);
    let e = tag(&r, &args()).expect_err("estimate").to_string();
    assert!(e.contains("past --max-cost"), "{e}");
    assert_eq!(r.calls(), 0);

    r.cli.max_cost = 12.0;
    let e = tag(&r, &args()).expect_err("halted").to_string();
    assert!(e.contains("stopped at --max-cost"), "{e}");
    let first = r.calls();
    assert!((3..=4).contains(&first), "{first}");
    assert_eq!(stored(&r).len(), first, "what was paid for is stored");

    r.cli.max_cost = 0.0;
    tag(&r, &args()).expect("the rest");
    assert_eq!(r.calls(), 10, "nothing was bought twice");
}

#[test]
fn offline_tagging_calls_no_api_and_continues_its_own_output() {
    let r = Rig::new("tag-offline", "0", World::new(model));
    let (traces, tax, out) = (
        r.dir.file("traces.jsonl"),
        r.dir.file("tax.json"),
        r.dir.file("out.jsonl"),
    );
    let line = |id: &str, t: &str| json!({ "trace_id": id, "text": t }).to_string() + "\n";
    std::fs::write(&traces, line("a", "BAD-alpha") + &line("b", "fine")).expect("write");
    let files = Some((traces.as_str(), tax.as_str(), out.as_str()));
    let a = TagArgs { files, ..args() };

    std::fs::write(&tax, list("", "draft", &["alpha"]).to_string()).expect("write");
    let e = tag(&r, &a).expect_err("a draft").to_string();
    assert!(e.contains("\"status\" to \"frozen\""), "{e}");

    std::fs::write(&tax, list("", "frozen", &["alpha"]).to_string()).expect("write");
    assert_eq!(tag(&r, &a).expect("first").tagged, 2);
    std::fs::write(
        &traces,
        line("a", "BAD-alpha") + &line("b", "fine") + &line("c", "fine"),
    )
    .expect("write");
    assert_eq!(tag(&r, &a).expect("second").tagged, 1);
    assert_eq!(r.calls(), 3);
    assert_eq!(r.with(|w| w.requests.clone()), [], "no API was called");
    let written = std::fs::read_to_string(&out).expect("out");
    let ids: Vec<Value> = written
        .lines()
        .map(|l| serde_json::from_str::<Value>(l).expect("json")["trace_id"].clone())
        .collect();
    assert_eq!(ids, ["a", "b", "c"]);
}

#[test]
fn a_plan_asks_and_stores_nothing() {
    let r = Rig::new("tag-plan", "0", world());
    let a = TagArgs {
        plan: true,
        ..args()
    };
    assert_eq!(tag(&r, &a).expect("plan"), TagStats::default());
    assert_eq!((r.calls(), r.posts().len()), (0, 0));
}

#[test]
fn a_model_that_never_answers_usably_is_given_up_on() {
    let mut w = world();
    w.traces = (0..40)
        .map(|i| trace(&format!("t{i}"), Some("SCRAMBLE"), None))
        .collect();
    let r = Rig::new("tag-give-up", "0", w);
    let e = tag(&r, &args()).expect_err("hopeless").to_string();
    assert!(e.contains("keep failing"), "{e}");
    assert_eq!(r.calls(), 16, "one batch of eight, each repaired once");
    assert!(r.posts().is_empty());
}

/// A misspelt or unsupported query parameter answers with everybody's rows and no error.
#[test]
fn rows_the_query_did_not_ask_for_stop_the_run_before_anything_is_paid_for() {
    let r = Rig::new("tag-unfiltered", "0", world());
    let row = |project: &str, taxonomy: &str| {
        json!({ "project_id": project, "trace_id": "t-alpha", "taxonomy_id": taxonomy,
            "annotator": "m", "evidence_digest": "d" })
    };
    for foreign in [row("p", "tax-other"), row("q", "tax-1")] {
        // On the second page, behind a row that is fine.
        r.with(|w| w.annotations = vec![row("p", "tax-1"), foreign]);
        let e = tag(&r, &args()).expect_err("unfiltered").to_string();
        assert!(e.contains("does not filter as expected"), "{e}");
    }
    r.with(|w| {
        w.annotations.clear();
        w.lists[0]["project_id"] = json!("q");
    });
    let e = tag(&r, &args()).expect_err("another project's list");
    assert!(e.to_string().contains("got one of 'q'"), "{e:#}");
    assert_eq!((r.calls(), r.posts().len()), (0, 0));
}
