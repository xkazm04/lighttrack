//! The eligibility table: one event per refusal reason, each counted under its own name.

use lighttrack_core::time::{Duration, Timestamp};
use serde_json::{json, Value};

use lighttrack_core::LlmEvent;

use super::select::{classify, select, Refusal};
use super::window::{resolve_instant, sample, Strategy};

/// A replayable gateway-shaped event; `patch` overwrites top-level fields.
pub(super) fn event(id: &str, patch: Value) -> LlmEvent {
    let mut v = json!({
        "id": id, "project_id": "p", "provider": "claude", "model": "opus",
        "ts": "2026-12-01T10:00:00.000000000Z", "status": "success", "name": "triage",
        "input": { "system": "Classify the issue.",
                   "messages": [{ "role": "user", "content": format!("issue {id}") }] },
        "output": format!("RIGHT: issue {id}"),
        "metadata": { "redaction": { "policy": "none", "spans": 0 },
                      "gateway": { "route": "triage", "tools": false } },
    });
    for (k, val) in patch.as_object().expect("patch object") {
        v[k] = val.clone();
    }
    serde_json::from_value(v).expect("event fixture")
}

fn stamp(policy: &str) -> Value {
    json!({ "redaction": { "policy": policy } })
}

#[test]
fn a_replayable_event_keeps_its_own_system_prompt_and_served_answer() {
    let r = classify(&event("e1", json!({}))).expect("eligible");
    assert_eq!(r.system.as_deref(), Some("Classify the issue."));
    assert_eq!(r.user, "issue e1");
    assert_eq!(r.served_output, "RIGHT: issue e1");
    assert_eq!(r.served_target, "claude/opus");
    assert!(!r.scrubbed);

    // The other shapes a recorded prompt arrives in: a bare string, a bare message array with the
    // system turn inside it, text parts, and an output object without tool calls.
    let bare = classify(&event("e2", json!({ "input": "just a question" }))).unwrap();
    assert_eq!((bare.system, bare.user.as_str()), (None, "just a question"));
    let arr = classify(&event(
        "e3",
        json!({ "input": [{ "role": "system", "content": "S" },
                          { "role": "user", "content": [{ "type": "text", "text": "a" },
                                                        { "type": "text", "text": "b" }] }],
                "output": { "content": "answer" } }),
    ))
    .unwrap();
    assert_eq!(
        (arr.system.as_deref(), arr.user.as_str()),
        (Some("S"), "ab")
    );
    assert_eq!(arr.served_output, "answer");
    let scrubbed = event(
        "e4",
        json!({ "metadata": { "redaction": { "policy": "none", "scrub": true, "spans": 3 } } }),
    );
    assert!(classify(&scrubbed).unwrap().scrubbed);
}

#[test]
fn every_refusal_reason_is_counted_under_its_own_name() {
    let two_turns = json!({ "messages": [
        { "role": "user", "content": "a" }, { "role": "assistant", "content": "b" },
        { "role": "user", "content": "c" }] });
    let image = json!({ "messages": [{ "role": "user",
        "content": [{ "type": "image_url", "image_url": { "url": "x" } }] }] });
    let table: Vec<(LlmEvent, Refusal)> = vec![
        (
            event("r1", json!({ "status": "error" })),
            Refusal::StatusNotSuccess,
        ),
        (
            event("r2", json!({ "metadata": stamp("hash") })),
            Refusal::RedactionHash,
        ),
        (
            event("r3", json!({ "metadata": stamp("drop"), "input": null })),
            Refusal::RedactionDrop,
        ),
        (
            event("r4", json!({ "metadata": {} })),
            Refusal::NoRedactionStamp,
        ),
        (event("r5", json!({ "input": null })), Refusal::NoInput),
        (event("r6", json!({ "output": null })), Refusal::NoOutput),
        (
            event(
                "r7",
                json!({ "metadata": { "redaction": { "policy": "none" },
                                              "gateway": { "tools": true } } }),
            ),
            Refusal::Tools,
        ),
        (
            event("r8", json!({ "input": two_turns })),
            Refusal::MultiTurn,
        ),
        (
            event("r9", json!({ "input": image })),
            Refusal::UnsupportedInput,
        ),
        (
            event("r10", json!({ "output": { "text": "not the shape" } })),
            Refusal::UnsupportedOutput,
        ),
    ];
    let names: std::collections::BTreeSet<&str> = table.iter().map(|(_, r)| r.as_str()).collect();
    assert_eq!(
        names.len(),
        table.len(),
        "one row per reason, no reason twice"
    );
    for (ev, why) in &table {
        assert_eq!(classify(ev).unwrap_err(), *why, "event {}", ev.id);
    }

    let mut events: Vec<LlmEvent> = table.into_iter().map(|(e, _)| e).collect();
    events.push(event("ok1", json!({})));
    events.push(event("ok2", json!({})));
    // A tool call recorded on the output is the same refusal as the gateway's flag.
    events.push(event(
        "r11",
        json!({ "output": { "content": "", "tool_calls": [{ "id": "c1" }] } }),
    ));
    let sel = select(&events);
    assert_eq!((sel.of, sel.eligible.len()), (13, 2));
    assert_eq!(sel.ineligible.values().sum::<u32>(), 11);
    assert_eq!(sel.ineligible["tools"], 2);
    for name in names {
        assert!(sel.ineligible[name] >= 1, "{name} not counted");
    }
}

/// Zero eligible is an error that says why, in the operator's words, commonest reason first.
#[test]
fn nothing_eligible_names_the_reason() {
    let events: Vec<LlmEvent> = (0..3)
        .map(|i| event(&format!("h{i}"), json!({ "metadata": stamp("hash") })))
        .chain([event("t", json!({ "status": "timeout" }))])
        .collect();
    let sel = select(&events);
    assert!(sel.eligible.is_empty());
    let msg = sel.nothing_eligible().to_string();
    assert!(msg.contains("0 eligible of 4"), "{msg}");
    assert!(msg.contains("project redaction is hash (3)"), "{msg}");
    assert!(
        msg.find("redaction is hash").unwrap() < msg.find("did not succeed").unwrap(),
        "{msg}"
    );
    assert!(select(&[])
        .nothing_eligible()
        .to_string()
        .contains("no events in the window"));
}

#[test]
fn every_strategy_draws_a_set_and_returns_it_in_manifest_order() {
    let t0 = Timestamp::with_ymd_and_hms(2026, 12, 1, 0, 0, 0).unwrap();
    let mut pool = Vec::new();
    for i in 0..10u32 {
        let mut r = classify(&event(&format!("e{i:02}"), json!({}))).unwrap();
        r.ts = t0 + Duration::try_hours(i as i64).unwrap();
        r.served_target = if i < 8 { "claude/opus" } else { "codex/gpt" }.to_string();
        pool.push(r);
    }
    let ids = |v: &[super::select::Replayable]| -> Vec<String> {
        v.iter().map(|e| e.event_id.clone()).collect()
    };
    let recent = sample(pool.clone(), 3, Strategy::Recent);
    assert_eq!(ids(&recent), ["e07", "e08", "e09"]);

    // Stratified deals across served targets, so the 20% target is not sampled away.
    let strat = sample(pool.clone(), 4, Strategy::Stratified);
    assert_eq!(ids(&strat), ["e06", "e07", "e08", "e09"]);
    assert_eq!(
        strat
            .iter()
            .filter(|e| e.served_target == "codex/gpt")
            .count(),
        2
    );

    // Random is a function of the id set: any input order draws the same cohort.
    let random = sample(pool.clone(), 4, Strategy::Random);
    let mut shuffled = pool.clone();
    shuffled.reverse();
    shuffled.swap(1, 6);
    assert_eq!(ids(&sample(shuffled, 4, Strategy::Random)), ids(&random));
    assert_eq!(random.len(), 4);
    let mut sorted = ids(&random);
    sorted.sort();
    assert_eq!(sorted, ids(&random), "manifest order");

    // Asking for more than exist takes them all, once each.
    pool.push(pool[0].clone());
    assert_eq!(sample(pool, 50, Strategy::Stratified).len(), 10);
    assert!(Strategy::parse("errors").is_err());
}

#[test]
fn a_window_bound_is_relative_or_an_instant_and_always_fixed_width() {
    let now = Timestamp::with_ymd_and_hms(2026, 12, 14, 12, 0, 0).unwrap();
    assert_eq!(
        resolve_instant("7d", now).unwrap(),
        "2026-12-07T12:00:00.000000000Z"
    );
    assert_eq!(
        resolve_instant("36h", now).unwrap(),
        "2026-12-13T00:00:00.000000000Z"
    );
    assert_eq!(
        resolve_instant("90m", now).unwrap(),
        "2026-12-14T10:30:00.000000000Z"
    );
    assert_eq!(
        resolve_instant("2026-12-01T00:00:00+01:00", now).unwrap(),
        "2026-11-30T23:00:00.000000000Z"
    );
    for bad in ["", "7", "d", "-3d", "7w", "yesterday"] {
        assert!(
            resolve_instant(bad, now).is_err(),
            "{bad:?} must be refused"
        );
    }
}
