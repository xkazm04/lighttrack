//! Every prompt held to the contract's tool catalog.
//!
//! A prompt is prose that names tools, so nothing stops it naming one that was renamed away, or
//! steering an agent to a write the server would never list. These tests read every prompt's text
//! — with every argument given and with none — and check both against the one catalog.

use std::collections::{BTreeMap, BTreeSet};

use lighttrack_contract::mcp::{endpoint_for_tool, is_write_tool, tool_names, Writes};
use serde_json::{json, Value};

use crate::prompts;

/// `(prompt name, text)` for each prompt, once with every argument supplied and once with none.
fn texts() -> Vec<(String, String)> {
    let mut out = Vec::new();
    for p in prompts::list()["prompts"].as_array().expect("prompts") {
        let name = p["name"].as_str().expect("name");
        let mut full = serde_json::Map::new();
        for a in p["arguments"].as_array().into_iter().flatten() {
            full.insert(a["name"].as_str().expect("arg name").into(), json!("x1"));
        }
        for args in [Value::Object(full), json!({})] {
            let got = prompts::get(&json!({ "name": name, "arguments": args })).expect("get");
            let text = got["messages"][0]["content"]["text"]
                .as_str()
                .expect("text");
            out.push((name.to_string(), text.to_string()));
        }
    }
    out
}

/// The backticked snake_case words of a text: where a prompt names tools, arguments and fields.
fn backticked(text: &str) -> Vec<&str> {
    let ident = |t: &&str| {
        t.contains('_')
            && t.chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
    };
    text.split('`').skip(1).step_by(2).filter(ident).collect()
}

/// Does `word` read as a tool name? It opens with a verb some catalog tool opens with, and it is
/// not the name of a tool argument (`score_by` is an argument of `start_replay`, not a tool).
fn tool_like(word: &str) -> bool {
    let verbs: BTreeSet<&str> = tool_names()
        .iter()
        .filter_map(|n| n.split('_').next())
        .collect();
    let args: BTreeSet<&str> = lighttrack_contract::endpoints()
        .flat_map(|e| e.params.iter())
        .flat_map(|p| [Some(p.name), p.mcp_name])
        .flatten()
        .collect();
    word.split('_').next().is_some_and(|v| verbs.contains(v)) && !args.contains(word)
}

#[test]
fn every_tool_a_prompt_names_is_in_the_catalog() {
    let catalog: BTreeSet<&str> = tool_names().into_iter().collect();
    let mut named: BTreeMap<String, usize> = BTreeMap::new();
    for (prompt, text) in texts() {
        for word in backticked(&text).into_iter().filter(|w| tool_like(w)) {
            assert!(
                catalog.contains(word),
                "prompt '{prompt}' names `{word}`, which is not an MCP tool"
            );
            *named.entry(prompt.clone()).or_insert(0) += 1;
        }
    }
    // Not vacuous: every prompt names at least one tool, or the scan above proved nothing.
    for p in prompts::list()["prompts"].as_array().expect("prompts") {
        let name = p["name"].as_str().expect("name");
        assert!(
            named.get(name).copied().unwrap_or(0) > 0,
            "{name} names no tool"
        );
    }
}

/// The honest replacement for "prompts never trigger writes": exactly two prompts name a write
/// tool, each names exactly one, and both tools are ones an operate session may list. A prompt that
/// steered an agent to a ground-truth write would be steering it to a refusal — or, under the full
/// switch, to the thing an agent must not do.
#[test]
fn the_only_writes_a_prompt_names_are_the_two_operate_tools() {
    let mut writes: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for (prompt, text) in texts() {
        for word in backticked(&text).into_iter().filter(|w| is_write_tool(w)) {
            let e = endpoint_for_tool(word).expect("a write tool has an endpoint");
            assert!(
                Writes::Operate.allows(e) && !e.ground_truth,
                "prompt '{prompt}' names `{word}`, which an operate session may not call"
            );
            writes
                .entry(prompt.clone())
                .or_default()
                .insert(word.to_string());
        }
    }
    let expected: BTreeMap<String, BTreeSet<String>> = [
        ("replay-my-change", "start_replay"),
        ("why-red", "enqueue_benchmark"),
    ]
    .iter()
    .map(|(p, t)| (p.to_string(), BTreeSet::from([t.to_string()])))
    .collect();
    assert_eq!(writes, expected);
}

fn text_of(name: &str, args: Value) -> String {
    let got = prompts::get(&json!({ "name": name, "arguments": args })).expect("get");
    got["messages"][0]["content"]["text"]
        .as_str()
        .expect("text")
        .to_string()
}

#[test]
fn why_red_reads_the_evidence_and_ends_on_a_targeted_rerun_that_is_never_a_verdict() {
    let t = text_of("why-red", json!({ "benchmark": "b-42", "run": "r-7" }));
    for needle in [
        "check_benchmark_gate",
        "get_benchmark_regression",
        "get_benchmark_case_stats",
        "get_replay",
        "run `r-7`",
        "lt-runner bench --benchmark b-42 --cases",
        "`cases`",
        "`max_cost_usd`",
        "never a verdict or a baseline",
        "do not start a run",
    ] {
        assert!(t.contains(needle), "missing {needle:?}");
    }
    // Without a benchmark it asks, and proposes no run at all.
    let bare = text_of("why-red", json!({}));
    assert!(bare.contains("list_benchmarks") && !bare.contains("enqueue_benchmark"));
}

#[test]
fn replay_my_change_says_what_it_spends_and_what_to_do_without_operate_mode() {
    let args =
        json!({ "project": "p1", "name": "triage", "candidate": "claude/sonnet", "since": "7d" });
    let t = text_of("replay-my-change", args);
    for needle in [
        "start_replay",
        "is not in your tool list",
        "lt-runner replay --project p1 --name triage --candidate claude/sonnet --since 7d",
        "`max_cost_usd`",
        "Poll `get_replay`",
        "`pending`",
        "`transitions`",
        "`flips`",
        "`aa_floor`",
        "fixed-set difference",
        "not a claim about future traffic",
    ] {
        assert!(t.contains(needle), "missing {needle:?}");
    }
    // The job queue is admin-only: the prompt must not send an operate key there.
    assert!(!t.contains("`get_job`"));
    let bare = text_of("replay-my-change", json!({ "project": "p1" }));
    assert!(
        bare.contains("First ask the user for: name, candidate, since"),
        "{bare}"
    );
}

#[test]
fn propose_cases_hands_ground_truth_to_a_human() {
    let t = text_of("propose-cases", json!({ "benchmark": "b-42" }));
    for needle in [
        "get_benchmark_case_stats",
        "lt-runner spec propose --benchmark b-42",
        "--from stats,outcomes,replays,regression",
        "a mined case needs a target that can fail it",
        "You cannot apply ground truth through this server",
        "lt-runner spec apply",
        "An operate key is refused on every ground-truth route",
    ] {
        assert!(t.contains(needle), "missing {needle:?}");
    }
    assert!(text_of("propose-cases", json!({})).contains("list_benchmarks"));
}
