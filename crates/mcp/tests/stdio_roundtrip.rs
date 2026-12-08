//! The real binary over real pipes: stdout must carry exactly one JSON-RPC reply per request and
//! nothing else, and malformed input must earn the spec's error codes rather than silence.
//! None of these requests reaches the API, so no server is needed.

use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};

use serde_json::{json, Value};

fn session(lines: &[&str]) -> Vec<Value> {
    let mut child = Command::new(env!("CARGO_BIN_EXE_lt-mcp"))
        .env("LIGHTTRACK_URL", "http://127.0.0.1:1")
        .env_remove("LIGHTTRACK_MCP_ALLOW_WRITES")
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
