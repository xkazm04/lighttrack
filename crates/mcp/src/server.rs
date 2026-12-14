//! One inbound line of the stdio session: parse it, classify it, route it, answer it. `main` only
//! feeds lines in; everything that decides *which JSON-RPC error* a malformed input earns lives here
//! so it can be tested without a process.

use std::io::Write;

use lighttrack_contract::mcp::Writes;
use serde_json::{json, Value};

use crate::client::Client;
use crate::{errors, prompts, resources, rpc, tools};

/// Handle one line of input, writing at most one response to `out`.
///
/// A line that is not JSON is a `-32700` parse error with a null id (the id could not be read), not
/// something to drop: a client that sent it is otherwise left waiting on a reply that never comes.
/// JSON that is not a request object (a bare value, or the unsupported batch array) is `-32600`.
pub(crate) fn handle_line(c: &Client, writes: Writes, line: &str, out: &mut impl Write) {
    let msg: Value = match serde_json::from_str(line) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("parse error: {e}");
            return rpc::send_error(out, None, rpc::PARSE_ERROR, &format!("parse error: {e}"));
        }
    };
    let Some(obj) = msg.as_object() else {
        return rpc::send_error(
            out,
            None,
            rpc::INVALID_REQUEST,
            "invalid request: expected a JSON-RPC request object (batches are not supported)",
        );
    };
    let id = obj.get("id").cloned();
    let Some(method) = obj.get("method").and_then(Value::as_str) else {
        // A response to a server-initiated request carries `result`/`error` and no `method`; this
        // server initiates none, so there is nothing to correlate and nothing to answer.
        if obj.contains_key("result") || obj.contains_key("error") {
            return;
        }
        return rpc::send_error(
            out,
            id,
            rpc::INVALID_REQUEST,
            "invalid request: missing string `method`",
        );
    };
    let params = obj.get("params").cloned().unwrap_or(Value::Null);
    eprintln!("-> {method}");

    match method {
        "initialize" => rpc::send_result(out, id, rpc::initialize_result(&params)),
        "tools/list" => rpc::send_result(out, id, tools::list(writes)),
        "tools/call" => match tools::call(c, writes, &params) {
            Ok(v) => rpc::send_result(out, id, v),
            Err((code, m)) => rpc::send_error(out, id, code, &m),
        },
        "ping" => rpc::send_result(out, id, json!({})),
        "prompts/list" => rpc::send_result(out, id, prompts::list()),
        "prompts/get" => match prompts::get(&params) {
            Ok(v) => rpc::send_result(out, id, v),
            Err(e) => rpc::send_error(out, id, rpc::INVALID_PARAMS, &e),
        },
        "resources/list" => rpc::send_result(out, id, resources::list()),
        "resources/templates/list" => rpc::send_result(out, id, resources::templates_list()),
        "resources/read" => match resources::read(c, &params) {
            Ok(v) => rpc::send_result(out, id, v),
            Err(e) => rpc::send_error(out, id, rpc::INVALID_PARAMS, &errors::map_error(&e)),
        },
        // Notifications carry no id and need no response.
        _ if id.is_none() => {}
        other => rpc::send_error(
            out,
            id,
            rpc::METHOD_NOT_FOUND,
            &format!("method not found: {other}"),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reply(line: &str) -> Option<Value> {
        let mut out = Vec::new();
        handle_line(&Client::for_test(), Writes::Off, line, &mut out);
        let s = String::from_utf8(out).expect("utf8");
        (!s.trim().is_empty()).then(|| serde_json::from_str(s.trim()).expect("one JSON line"))
    }

    fn code(line: &str) -> i64 {
        reply(line).expect("an error reply")["error"]["code"]
            .as_i64()
            .expect("error code")
    }

    #[test]
    fn unparseable_line_is_a_parse_error_with_null_id() {
        let r = reply("{not json").expect("a reply, not silence");
        assert_eq!(r["error"]["code"], -32700);
        assert!(r["id"].is_null());
    }

    #[test]
    fn non_request_json_is_an_invalid_request() {
        assert_eq!(code("42"), -32600);
        assert_eq!(
            code(r#"[{"jsonrpc":"2.0","id":1,"method":"ping"}]"#),
            -32600
        );
        assert_eq!(code(r#"{"jsonrpc":"2.0","id":1}"#), -32600);
        assert_eq!(code(r#"{"jsonrpc":"2.0","id":1,"method":7}"#), -32600);
    }

    #[test]
    fn unknown_method_is_not_found_but_an_unknown_notification_is_silent() {
        let r = reply(r#"{"jsonrpc":"2.0","id":3,"method":"nope"}"#).expect("reply");
        assert_eq!(r["error"]["code"], -32601);
        assert_eq!(r["id"], 3);
        assert!(reply(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#).is_none());
        assert!(reply(r#"{"jsonrpc":"2.0","id":9,"result":{}}"#).is_none());
    }

    #[test]
    fn malformed_tools_call_is_invalid_params() {
        for params in [
            r#""x""#,
            "{}",
            r#"{"name":5}"#,
            r#"{"name":""}"#,
            r#"{"name":"list_projects","arguments":[1]}"#,
            r#"{"name":"no_such_tool"}"#,
        ] {
            let line =
                format!(r#"{{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{params}}}"#);
            assert_eq!(code(&line), -32602, "{params}");
        }
    }

    #[test]
    fn a_known_tool_failing_stays_an_in_band_tool_error() {
        // A write tool with writes off: a real tool, refused by policy — a result, not a fault.
        let r = reply(
            r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"upsert_use_case","arguments":{}}}"#,
        )
        .expect("reply");
        assert!(r.get("error").is_none(), "{r}");
        assert_eq!(r["result"]["isError"], true);
    }
}
