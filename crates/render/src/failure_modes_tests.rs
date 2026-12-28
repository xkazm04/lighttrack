use super::*;
use serde_json::json;

fn summary_of(state: &str) -> Value {
    json!({
        "project_id": "p", "state": state, "note": "N0TE",
        "taxonomy": { "id": "t1", "name": "agent", "version": 2, "status": "frozen",
                      "frozen_at": "2026-12-01T10:00:00Z", "frozen_by": "key-1" },
        "bucket": "week", "traces_tagged": 40, "none_fit": 4, "clean": 9, "random_traces": 31,
        "modes": [
            { "key": "wrong-tool", "title": "Wrong tool", "tagged": 27, "estimated_share": 0.125,
              "first_seen": "2026-11-02T08:00:00Z", "last_seen": "2026-12-09T08:00:00Z",
              "example_trace_ids": ["tr-1", "tr-2"],
              "buckets": [{ "start": "2026-11-30", "count": 1 },
                          { "start": "2026-12-07", "count": 2 }] },
            { "key": "gave-up", "title": "Gave up", "tagged": 0,
              "example_trace_ids": [], "buckets": [] }
        ]
    })
}

#[test]
fn the_counts_are_printed_with_what_they_are_not() {
    let md = summary(&summary_of("tagged")).expect("rendered");
    for want in [
        "agent v2",
        "by key-1",
        "40 trace(s) tagged: 9 with no failure, 4 failing",
        "wrong-tool",
        "12.5%",
        "2026-12-07: 2, 2026-11-30: 1",
        "`tr-1`, `tr-2`",
        "N0TE",
    ] {
        assert!(md.contains(want), "missing {want:?} in\n{md}");
    }
}

#[test]
fn the_empty_states_are_three_different_answers() {
    let mut untagged = summary_of("nothing_tagged");
    untagged["traces_tagged"] = json!(0);
    let pages = [
        summary(&json!({ "state": "no_taxonomy", "note": "a" })).expect("none"),
        summary(&json!({ "state": "draft_only", "note": "b", "taxonomy": {} })).expect("draft"),
        summary(&untagged).expect("untagged"),
    ];
    for (page, want) in
        pages
            .iter()
            .zip(["No failure taxonomy", "Draft only", "Nothing tagged yet"])
    {
        assert!(page.contains(want), "{page}");
        assert!(
            !page.contains("| Mode"),
            "an empty table reads as a zero: {page}"
        );
    }
}

#[test]
fn a_list_shows_its_definitions_and_a_draft_says_how_to_freeze() {
    let v = json!({
        "id": "t9", "name": "agent", "version": 1, "status": "draft", "proposed_by": "model:x",
        "traces_read": 60, "last_new_mode_at": 22,
        "modes": [{ "key": "wrong-tool", "title": "Wrong tool", "definition": "Calls the wrong one.",
                    "exclusions": ["A slow tool."], "example_trace_ids": ["tr-1"] }]
    });
    let md = taxonomy(&v).expect("rendered");
    for want in [
        "Calls the wrong one.",
        "Not this: A slow tool.",
        "last new mode at 22",
        "lt failures freeze t9",
    ] {
        assert!(md.contains(want), "missing {want:?} in\n{md}");
    }
    let list = taxonomies(&json!({ "taxonomies": [v] })).expect("rendered");
    assert!(list.contains("Drafts only"), "{list}");
    let none = taxonomies(&json!({ "taxonomies": [] })).expect("rendered");
    assert!(none.contains("not the same as nothing failing"), "{none}");
}

#[test]
fn an_annotation_page_tells_clean_from_unnamed() {
    let row = |trace: &str, modes: Value, none_fit: bool| {
        json!({ "trace_id": trace, "modes": modes, "none_fit": none_fit, "annotator": "model:x",
                "created_at": "2026-12-09T08:00:00Z" })
    };
    let md = annotations(&json!({
        "annotations": [
            row("a", json!([{ "key": "wrong-tool", "score": 0.8 }]), false),
            row("b", json!([]), true),
            row("c", json!([]), false),
        ],
        "next_cursor": "abc"
    }))
    .expect("rendered");
    for want in [
        "wrong-tool 0.80",
        "(no mode fits)",
        "(no failure)",
        "does not give a rate",
        "cursor `abc`",
    ] {
        assert!(md.contains(want), "missing {want:?} in\n{md}");
    }
}
