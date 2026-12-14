//! The real binary over real pipes: stdout must carry exactly one JSON-RPC reply per request and
//! nothing else, and malformed input must earn the spec's error codes rather than silence.
//! None of these requests reaches the API, so no server is needed.

use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};

use serde_json::{json, Value};

fn session(lines: &[&str]) -> Vec<Value> {
    session_with(None, lines)
}

/// One session with `LIGHTTRACK_MCP_ALLOW_WRITES` set to `writes`, or unset.
fn session_with(writes: Option<&str>, lines: &[&str]) -> Vec<Value> {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_lt-mcp"));
    cmd.env("LIGHTTRACK_URL", "http://127.0.0.1:1")
        .env_remove("LIGHTTRACK_MCP_ALLOW_WRITES");
    if let Some(w) = writes {
        cmd.env("LIGHTTRACK_MCP_ALLOW_WRITES", w);
    }
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn lt-mcp");
    {
        let mut stdin = child.stdin.take().expect("stdin");
        for l in lines {
            writeln!(stdin, "{l}").expect("write");
        }
    } // stdin closes: the server's read loop ends
    let out = BufReader::new(child.stdout.take().expect("stdout"));
    let replies = out
        .lines()
        .map(|l| serde_json::from_str(&l.expect("line")).expect("stdout is JSON-RPC only"))
        .collect();
    child.wait().expect("exit");
    replies
}

#[test]
fn initialize_negotiates_and_malformed_input_gets_spec_errors() {
    let replies = session(&[
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"1999-01-01"}}"#,
        "this is not json",
        r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
        r#"{"jsonrpc":"2.0","id":2,"method":"nope"}"#,
        r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"no_such_tool"}}"#,
        r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{}}"#,
        r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"upsert_use_case","arguments":{}}}"#,
        r#"{"jsonrpc":"2.0","id":6,"method":"tools/list"}"#,
    ]);
    // The notification earns no reply: 7 requests/garbage lines, 7 replies.
    assert_eq!(replies.len(), 7, "{replies:?}");

    assert_eq!(replies[0]["id"], 1);
    assert_eq!(replies[0]["result"]["protocolVersion"], "2025-06-18");

    assert_eq!(replies[1]["error"]["code"], -32700);
    assert_eq!(replies[1]["id"], Value::Null);

    assert_eq!(replies[2]["error"]["code"], -32601);
    assert_eq!(replies[2]["id"], 2);

    assert_eq!(replies[3]["error"]["code"], -32602);
    assert!(replies[3]["error"]["message"]
        .as_str()
        .unwrap_or_default()
        .contains("unknown tool"));
    assert_eq!(replies[4]["error"]["code"], -32602);

    // A real tool refused by the write gate is a result the agent can read, not a protocol fault.
    assert_eq!(replies[5]["id"], 5);
    assert_eq!(replies[5]["result"]["isError"], json!(true));

    assert!(replies[6]["result"]["tools"]
        .as_array()
        .is_some_and(|t| !t.is_empty()));
}

/// `LIGHTTRACK_MCP_ALLOW_WRITES=operate` is the agent's setting: the run-starting tools are listed
/// and callable, and a ground-truth write is neither listed nor run — it is refused in band, in
/// words that tell the agent not to go looking for a broader key.
#[test]
fn operate_mode_lists_run_tools_and_refuses_ground_truth_writes() {
    let replies = session_with(
        Some("operate"),
        &[
            r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#,
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"record_label","arguments":{"subject":"event:e1","value":1,"labeler":"agent"}}}"#,
        ],
    );
    assert_eq!(replies.len(), 2, "{replies:?}");
    let names: Vec<&str> = replies[0]["result"]["tools"]
        .as_array()
        .expect("tools")
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    assert!(names.contains(&"enqueue_benchmark"), "{names:?}");
    // A traffic replay is the other run an agent may start: it measures answers production
    // already gave and writes nothing a measurement is read against.
    assert!(names.contains(&"start_replay"), "{names:?}");
    let start = replies[0]["result"]["tools"]
        .as_array()
        .expect("tools")
        .iter()
        .find(|t| t["name"] == "start_replay")
        .expect("start_replay");
    assert_eq!(start["annotations"]["readOnlyHint"], json!(false));
    let props = &start["inputSchema"]["properties"];
    for arg in ["name", "candidate", "since", "aa", "max_cost_usd"] {
        assert!(
            props.get(arg).is_some(),
            "start_replay lacks `{arg}`: {props}"
        );
    }
    // The mode is not the agent's to choose: the tool always queues.
    assert!(props.get("mode").is_none(), "{props}");
    assert!(names.contains(&"list_labels"), "reads stay listed");
    for hidden in [
        "record_label",
        "record_score",
        "create_rubric",
        "enqueue_job",
    ] {
        assert!(
            !names.contains(&hidden),
            "{hidden} is listed in operate mode"
        );
    }

    assert_eq!(replies[1]["id"], 2);
    assert_eq!(replies[1]["result"]["isError"], json!(true));
    let text = replies[1]["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_default();
    assert!(text.contains("not available in operate mode"), "{text}");
}

/// The full switch is unchanged, and a typo is off rather than on.
#[test]
fn the_full_write_switch_and_a_typo_behave_as_before() {
    let list = r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#;
    let has = |writes: Option<&str>, tool: &str| {
        session_with(writes, &[list])[0]["result"]["tools"]
            .as_array()
            .expect("tools")
            .iter()
            .any(|t| t["name"] == tool)
    };
    assert!(has(Some("1"), "record_label"));
    assert!(has(Some("on"), "enqueue_benchmark"));
    assert!(!has(Some("operat"), "enqueue_benchmark"));
    assert!(!has(None, "enqueue_benchmark"));
}

/// The operator journeys (track residue) over the real protocol: listed beside the reporting
/// prompts, each resolvable, and resolvable in a read-only session too — a prompt is text, and the
/// write gate is the tool list, so `replay-my-change` must still answer and say what to do.
#[test]
fn the_operator_prompts_are_listed_and_resolve_in_a_read_only_session() {
    let replies = session(&[
        r#"{"jsonrpc":"2.0","id":1,"method":"prompts/list"}"#,
        r#"{"jsonrpc":"2.0","id":2,"method":"prompts/get","params":{"name":"why-red","arguments":{"benchmark":"b-1"}}}"#,
        r#"{"jsonrpc":"2.0","id":3,"method":"prompts/get","params":{"name":"replay-my-change","arguments":{"project":"p","name":"triage","candidate":"claude/sonnet","since":"7d"}}}"#,
        r#"{"jsonrpc":"2.0","id":4,"method":"prompts/get","params":{"name":"propose-cases","arguments":{"benchmark":"b-1"}}}"#,
        r#"{"jsonrpc":"2.0","id":5,"method":"tools/list"}"#,
    ]);
    assert_eq!(replies.len(), 5);
    let names: Vec<&str> = replies[0]["result"]["prompts"]
        .as_array()
        .expect("prompts")
        .iter()
        .filter_map(|p| p["name"].as_str())
        .collect();
    for want in [
        "why-red",
        "replay-my-change",
        "propose-cases",
        "cost-report",
    ] {
        assert!(names.contains(&want), "{want} not in {names:?}");
    }
    let text = |i: usize| {
        replies[i]["result"]["messages"][0]["content"]["text"]
            .as_str()
            .unwrap_or_default()
            .to_string()
    };
    assert!(text(1).contains("check_benchmark_gate") && text(1).contains("--cases"));
    assert!(text(2).contains("start_replay") && text(2).contains("not in your tool list"));
    assert!(text(3).contains("lt-runner spec propose --benchmark b-1"));
    // And the session it resolved in really is the one the prompt describes: no write tool listed.
    let tools: Vec<&str> = replies[4]["result"]["tools"]
        .as_array()
        .expect("tools")
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    assert!(tools.contains(&"get_replay") && !tools.contains(&"start_replay"));
}
