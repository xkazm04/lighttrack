use super::*;
use crate::{TraceDrift, TraceEvidence};
use serde_json::{json, Value};

fn event(id: &str, ts: &str, output: Option<&str>) -> LlmEvent {
    let mut v = json!({ "id": id, "trace_id": "t", "model": "m", "ts": ts });
    if let Some(o) = output {
        v["output"] = json!(o);
    }
    serde_json::from_value(v).expect("event")
}

fn trace(events: Vec<LlmEvent>) -> Trace {
    Trace::from_events(events).expect("trace")
}

#[test]
fn a_later_step_changes_a_whole_trace_verdict_and_only_grows_a_root_one() {
    let a = event("a", "2026-01-01T00:00:00Z", Some("first"));
    let b = event("b", "2026-01-01T00:00:01Z", Some("second"));
    let before = trace(vec![a.clone()]);
    let after = trace(vec![a, b]);
    let drift = |e| before.coverage_of(e).drift(&after.coverage_of(e));
    assert_eq!(drift(TraceEvidence::Root), TraceDrift::Grown);
    assert_eq!(drift(TraceEvidence::Trace), TraceDrift::Changed);
}

#[test]
fn a_length_limit_shortens_the_text_and_leaves_the_digest_alone() {
    let t = trace(vec![event(
        "a",
        "2026-01-01T00:00:00Z",
        Some(&"x".repeat(500)),
    )]);
    let whole = transcript(&t, &TranscriptOptions::default());
    let cut = transcript(&t, &TranscriptOptions { max_chars: 200 });
    assert_eq!((whole.shortened, cut.shortened), (0, 1));
    assert!(cut.text.chars().count() <= 200);
    assert_eq!(whole.digest, cut.digest);
}

#[test]
fn a_trace_that_stored_no_text_says_so() {
    let t = trace(vec![event("a", "2026-01-01T00:00:00Z", None)]);
    assert!(!transcript(&t, &TranscriptOptions::default()).has_text);
    // An empty string is stored and still nothing to read.
    let t = trace(vec![event("a", "2026-01-01T00:00:00Z", Some(""))]);
    assert!(!transcript(&t, &TranscriptOptions::default()).has_text);
}

/// A step at second `n`, with `extra` laid over it.
fn step(n: usize, extra: Value) -> LlmEvent {
    let mut v = json!({
        "id": format!("e{n:03}"), "trace_id": "t", "model": "m",
        "ts": format!("2026-01-01T00:{:02}:{:02}Z", n / 60, n % 60),
    });
    for (k, x) in extra.as_object().expect("object") {
        v[k] = x.clone();
    }
    serde_json::from_value(v).expect("event")
}

/// An agent of `n` steps whose every input repeats everything said before it.
fn agent(n: usize, filler: usize) -> Vec<LlmEvent> {
    let pad = "z".repeat(filler);
    let mut history = vec![
        json!({ "role": "system", "content": "Follow the refund policy." }),
        json!({ "role": "user", "content": "REQUEST refund my order" }),
    ];
    let mut out = Vec::new();
    for i in 0..n {
        let answer = if i + 1 == n {
            json!({ "role": "assistant", "content": "FINAL your refund is on its way" })
        } else {
            json!({ "role": "assistant", "content": null, "tool_calls": [{
                "id": format!("c{i}"), "type": "function",
                "function": { "name": "lookup", "arguments": format!("{{\"n\": {i}}}") } }] })
        };
        out.push(step(i, json!({ "input": history, "output": answer })));
        history.push(answer);
        history.push(json!({ "role": "tool", "tool_call_id": format!("c{i}"),
            "content": format!("row-{i}-found {pad}") }));
    }
    out
}

#[test]
fn a_twenty_step_trace_prints_each_message_once() {
    let t = transcript(&trace(agent(20, 0)), &TranscriptOptions::default());
    assert_eq!((t.steps, t.shortened), (20, 0));
    let count = |s: &str| t.text.matches(s).count();
    assert_eq!(count("Follow the refund policy."), 1);
    assert_eq!(count("REQUEST"), 1);
    assert_eq!(count("FINAL"), 1);
    for i in 0..19 {
        // The arguments and the result of every call, each once, the result naming its tool.
        assert_eq!(count(&format!("assistant calls lookup({{\"n\":{i}}})")), 1);
        assert_eq!(count(&format!("tool result (lookup): row-{i}-found")), 1);
    }
    assert_eq!(count("[step "), 20);
}

#[test]
fn the_transcript_grows_with_the_trace_and_not_with_its_square() {
    let len = |n| {
        let all = TranscriptOptions {
            max_chars: usize::MAX,
        };
        transcript(&trace(agent(n, 200)), &all).text.len()
    };
    assert!(len(40) < len(20) * 11 / 5, "{} vs {}", len(40), len(20));
}

#[test]
fn a_prompt_kept_as_one_growing_string_prints_only_what_was_added() {
    let base = format!("You are a clerk. {}", "rule ".repeat(60));
    let second = format!("{base}\nAssistant: hello\nUser: and now?");
    let t = transcript(
        &trace(vec![
            step(0, json!({ "input": base, "output": "hello" })),
            step(1, json!({ "input": second, "output": "done" })),
            // A short shared opening is not history.
            step(2, json!({ "input": "You are a poet.", "output": "ode" })),
        ]),
        &TranscriptOptions::default(),
    );
    assert_eq!(t.text.matches("You are a clerk.").count(), 1);
    assert!(t.text.contains("Assistant: hello\nUser: and now?"));
    assert!(t.text.contains("user: You are a poet."));
}

#[test]
fn a_message_said_twice_is_printed_twice() {
    let turn = |r: &str, c: &str| json!({ "role": r, "content": c });
    let first = json!([turn("user", "yes")]);
    let second = json!([
        turn("user", "yes"),
        turn("assistant", "sure?"),
        turn("user", "yes")
    ]);
    let t = transcript(
        &trace(vec![
            step(0, json!({ "input": first, "output": "sure?" })),
            step(1, json!({ "input": second, "output": "done" })),
        ]),
        &TranscriptOptions::default(),
    );
    assert_eq!(t.text.matches("user: yes").count(), 2);
    assert_eq!(t.text.matches("sure?").count(), 1);
}

#[test]
fn an_agents_own_span_is_closed_after_its_steps() {
    let t = trace(vec![
        step(
            0,
            json!({ "span_id": "root", "name": "agent", "input": "ask", "output": "ANSWER" }),
        ),
        step(
            1,
            json!({ "span_id": "c1", "parent_span_id": "root", "input": "ask", "output": "thinking it over" }),
        ),
        step(
            2,
            json!({ "span_id": "c2", "parent_span_id": "root", "input": "go on", "output": "ANSWER" }),
        ),
    ]);
    let r = transcript(&t, &TranscriptOptions::default());
    assert_eq!(r.text.matches("ANSWER").count(), 1);
    assert_eq!(r.text.matches("user: ask").count(), 1);
    let at = |s: &str| {
        r.text
            .find(s)
            .unwrap_or_else(|| panic!("{s} in {}", r.text))
    };
    assert!(at("[step 1] agent") < at("[step 3]"));
    assert!(at("ANSWER") < at("[step 1 finished]"));
}

#[test]
fn an_error_is_printed_where_it_happened() {
    let t = transcript(
        &trace(vec![
            step(
                0,
                json!({ "input": "q", "status": "timeout", "error": "gave up after 30s" }),
            ),
            step(1, json!({ "input": "q", "output": "a" })),
        ]),
        &TranscriptOptions::default(),
    );
    assert!(t.text.contains("timeout: gave up after 30s"));
}

#[test]
fn shortening_keeps_the_request_and_the_answer_and_says_what_it_cut() {
    let t = trace(agent(20, 2_000));
    let whole = transcript(&t, &TranscriptOptions::default());
    // Every part still fits once the long ones are cut to a common length.
    let some = transcript(&t, &TranscriptOptions { max_chars: 12_000 });
    // Not even at their shortest: the middle goes.
    let few = transcript(&t, &TranscriptOptions { max_chars: 2_000 });
    assert_eq!(whole.shortened, 0);
    for (r, max) in [(&some, 12_000), (&few, 2_000)] {
        assert!(r.text.chars().count() <= max, "{}", r.text.chars().count());
        assert!(r.shortened > 0);
        assert!(r.text.contains("user: REQUEST refund my order\n"));
        assert!(r
            .text
            .contains("assistant: FINAL your refund is on its way\n"));
        assert_eq!(r.digest, whole.digest);
    }
    assert_eq!(some.text.matches("characters removed ...]").count(), 19);
    assert!(few.text.contains("parts of steps "), "{}", few.text);
}

/// Every limit, including ones smaller than the headings, and text cut inside multi-byte runs.
#[test]
fn no_limit_is_ever_exceeded() {
    let mut events = agent(12, 300);
    events.push(step(
        50,
        json!({ "input": "é".repeat(3_000), "output": "ü".repeat(3_000) }),
    ));
    let t = trace(events);
    for max in (0..9_000).step_by(37) {
        let r = transcript(&t, &TranscriptOptions { max_chars: max });
        assert!(r.text.chars().count() <= max, "{max}");
    }
}

/// How much each cut removed is exact, so the marker can be believed.
#[test]
fn a_cut_states_exactly_what_it_removed() {
    let t = trace(vec![step(
        0,
        json!({ "input": "q", "output": "x".repeat(5_000) }),
    )]);
    let r = transcript(&t, &TranscriptOptions { max_chars: 1_000 });
    let removed: usize = r
        .text
        .split("[... ")
        .nth(1)
        .and_then(|s| s.split(' ').next())
        .and_then(|n| n.parse().ok())
        .expect("a marker");
    assert_eq!(r.text.matches('x').count() + removed, 5_000);
}

#[test]
fn the_digest_does_not_depend_on_arrival_order() {
    let mut events = agent(8, 0);
    // Two steps that started in the same instant.
    events[4].ts = events[3].ts;
    let digest = |e: Vec<LlmEvent>| transcript(&trace(e), &TranscriptOptions::default()).digest;
    let expected = digest(events.clone());
    for turn in 1..events.len() {
        let mut moved = events.clone();
        moved.rotate_left(turn);
        moved.swap(0, 5);
        assert_eq!(digest(moved), expected);
    }
}

/// Pinned: a different digest for the same stored spans makes every whole-trace verdict read as
/// changed, and the next scoring cycle pays for all of them again. Move this value on purpose only.
#[test]
fn the_digest_of_a_known_trace_is_pinned() {
    let r = transcript(&trace(agent(3, 0)), &TranscriptOptions::default());
    assert_eq!(r.digest, "34dc59974497a1cb", "{}", r.text);
}

#[test]
fn a_clipped_trace_says_so_outside_the_digest() {
    let clipped = |total| {
        let t = Trace::from_events_bounded(agent(4, 0), total).expect("trace");
        transcript(&t, &TranscriptOptions::default())
    };
    let (all, some) = (clipped(4), clipped(9));
    assert!(some
        .text
        .contains("the last 5 steps of this trace were not loaded"));
    assert_eq!(all.digest, some.digest);
}

#[test]
fn activity_reports_calls_and_how_the_trace_ended() {
    let a = activity(&trace(agent(4, 0)));
    assert_eq!(
        a.tool_requests,
        [
            "lookup({\"n\":0})",
            "lookup({\"n\":1})",
            "lookup({\"n\":2})"
        ]
    );
    assert!(!a.no_final_answer && !a.answer_cut_off && a.has_text);
    // The run stopped on a tool call.
    let mut stopped = agent(4, 0);
    stopped.pop();
    assert!(activity(&trace(stopped)).no_final_answer);
    // Outputs were never stored: nothing can be said about the answer.
    let blind = activity(&trace(vec![step(0, json!({ "input": "q" }))]));
    assert!(blind.has_text && !blind.no_final_answer);
    for cut in [
        json!({ "output": { "choices": [{ "message": { "role": "assistant", "content": "so" }, "finish_reason": "length" }] } }),
        json!({ "output": "so", "metadata": { "otel": { "finish_reasons": ["max_tokens"] } } }),
        json!({ "output": { "role": "assistant", "content": [{ "type": "text", "text": "so" }], "stop_reason": "max_tokens" } }),
    ] {
        assert!(
            activity(&trace(vec![step(0, cut.clone())])).answer_cut_off,
            "{cut}"
        );
    }
}
