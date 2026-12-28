//! Tool registry — the catalog comes from `lighttrack-contract`; this file routes `tools/call`.
//!
//! The list used to be assembled from four hand-kept catalogs living beside four dispatchers, which
//! is how a tool could be listed and unroutable, or routable and unlisted, and how an `outputSchema`
//! could lag the input schema it was supposed to describe. Now one table produces the list, the
//! write gate reads each endpoint's `mutating` flag rather than a second name list, and the tests in
//! `tool_contract` hold the generated surface to its pin.
//!
//! Write tools are only listed and callable when writes are enabled; otherwise calling one returns a
//! clear, safe error.

use lighttrack_contract::mcp::Writes;
use serde_json::{json, Value};

use crate::client::Client;
use crate::errors::map_error;
use crate::rpc::{more_results_line, tool_rendered, tool_text, ProtocolError, INVALID_PARAMS};
use crate::{prompts_tools, read, relay_tools, use_case_tools, write};

/// The `tools/list` payload. Write tools appear only as far as `writes` allows.
///
/// Relay reads are in the list unconditionally because they are side-effect-free; the relay's WRITE
/// surface (enqueue, cancel, and above all device enrolment, which mints a key) is absent from the
/// contract's `mcp` column entirely rather than gated behind the write flag — a key in a tool result
/// is a key in a transcript.
pub(crate) fn list(writes: Writes) -> Value {
    json!({ "tools": lighttrack_contract::mcp::tools(writes, crate::schemas::output_schema) })
}

/// Handle `tools/call`, returning MCP tool-result content (text + isError).
///
/// **The door catches panics.** This transport is stdio: one process hosting one session. A handler
/// that panics — a slice index on a malformed API response, an `expect` in a renderer — takes the
/// whole session down with it, and the agent sees its connection die with no explanation, mid-task.
/// A panic in one tool call is a bug in that tool, not a reason to end the conversation, so it
/// becomes an in-band `isError` result like any other failure and the server keeps serving.
///
/// The two channels stay distinct: protocol-level faults (unknown method, bad params) are JSON-RPC
/// errors raised by the caller in `main`; anything that goes wrong *inside* a tool — including this
/// — is a tool result with `isError: true`, which is what an agent can actually read and act on.
///
/// A request that is not a well-formed `tools/call` (no string `name`, non-object `arguments`, a
/// tool this server has never listed) is a JSON-RPC `-32602` error, as the MCP tools spec puts
/// "unknown tools" and malformed requests under protocol errors. A *known* tool whose own argument
/// validation fails, or that is write-gated, stays an in-band `isError` result: the model can read
/// that and retry, which is the point of the second channel.
pub(crate) fn call(c: &Client, writes: Writes, params: &Value) -> Result<Value, ProtocolError> {
    let bad = |m: &str| Err((INVALID_PARAMS, m.to_string()));
    let Some(obj) = params.as_object() else {
        return bad("tools/call params must be an object with a string `name`");
    };
    let name = match obj.get("name") {
        Some(Value::String(n)) if !n.is_empty() => n.clone(),
        _ => return bad("tools/call requires a non-empty string `name`"),
    };
    if !matches!(
        obj.get("arguments"),
        None | Some(Value::Null | Value::Object(_))
    ) {
        return bad("tools/call `arguments` must be an object");
    }
    if !lighttrack_contract::mcp::tool_names().contains(&name.as_str()) {
        return Err((INVALID_PARAMS, format!("unknown tool: {name}")));
    }
    Ok(guarded(&name, || call_inner(c, writes, params)))
}

/// Run one tool handler with the panic guard around it. Separate from [`call`] so the guard itself
/// is testable without an API to talk to — a guard nobody has watched catch anything is a comment.
fn guarded(name: &str, f: impl FnOnce() -> Value) -> Value {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)) {
        Ok(v) => v,
        Err(payload) => {
            let detail = panic_message(payload.as_ref());
            // stderr, never stdout: stdout is the JSON-RPC channel (CONTRIBUTING.md's invariant),
            // and a panic message printed there would corrupt the protocol on top of the bug.
            eprintln!("lt-mcp: tool '{name}' PANICKED: {detail}");
            tool_text(
                &format!(
                    "internal error: the '{name}' tool panicked ({detail}). This is a bug in \
                     lt-mcp, not something your arguments can fix — the session is still alive, so \
                     other tools remain usable. Details are on the server's stderr."
                ),
                true,
            )
        }
    }
}

/// The panic's own message, when it is one of the two shapes `panic!` produces.
fn panic_message(payload: &(dyn std::any::Any + Send)) -> String {
    if let Some(s) = payload.downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = payload.downcast_ref::<String>() {
        s.clone()
    } else {
        "non-string panic payload".to_string()
    }
}

fn call_inner(c: &Client, writes: Writes, params: &Value) -> Value {
    let name = params.get("name").and_then(Value::as_str).unwrap_or("");
    let args = params
        .get("arguments")
        .cloned()
        .unwrap_or_else(|| json!({}));

    // Paged read tools carry a keyset cursor out-of-band (the `X-Next-Cursor` header), so they route
    // through their own dispatch that returns `(body, next_cursor)`.
    if let Some(r) = read::dispatch_paged(c, name, &args) {
        return match r {
            Ok((v, cursor)) => render_result(name, &v, cursor.as_deref()),
            Err(e) => tool_text(&map_error(&e), true),
        };
    }

    let outcome = if let Some(r) = read::dispatch(c, name, &args) {
        r
    } else if let Some(r) = prompts_tools::read_dispatch(c, name, &args) {
        r
    } else if let Some(r) = relay_tools::read_dispatch(c, name, &args) {
        r
    } else if let Some(r) = use_case_tools::read_dispatch(c, name, &args) {
        r
    } else if lighttrack_contract::mcp::is_write_tool(name) {
        let allowed =
            lighttrack_contract::mcp::endpoint_for_tool(name).is_some_and(|e| writes.allows(e));
        if allowed {
            write::dispatch(c, name, &args)
                .or_else(|| prompts_tools::write_dispatch(c, name, &args))
                .or_else(|| use_case_tools::write_dispatch(c, name, &args))
                .unwrap_or_else(|| Err(format!("unknown tool: {name}")))
        } else {
            Err(write_refusal(name, writes))
        }
    } else {
        Err(format!("unknown tool: {name}"))
    };

    match outcome {
        Ok(v) => render_result(name, &v, None),
        Err(e) => tool_text(&map_error(&e), true),
    }
}

/// Why a write tool was not run, in words the agent can act on. In `operate` mode the answer is
/// not "turn writes on": the tool writes something an operate session is not allowed to write, and
/// saying so is what stops an agent from asking its operator for a broader key.
fn write_refusal(name: &str, writes: Writes) -> String {
    match writes {
        Writes::Operate => format!(
            "tool '{name}' is not available in operate mode (LIGHTTRACK_MCP_ALLOW_WRITES=operate): \
             this session may start a stored benchmark or a replay and read results, and may not \
             write labels, outcomes, policies, scores, baselines, datasets, rubrics, \
             failure-mode lists or configuration. Ask the operator to do it, do not ask for a broader key."
        ),
        _ => format!(
            "tool '{name}' performs writes, which are disabled. Restart lt-mcp with \
             LIGHTTRACK_MCP_ALLOW_WRITES=1 to enable (or =operate for the run-only tools)."
        ),
    }
}

/// The renderer kind a tool's result is shaped by. It is the endpoint's declared `render_kind`, not
/// the tool name: `enqueue_job` returns the job it created and renders as `get_job`, so a lookup by
/// name found nothing and dropped its `structuredContent` while its `outputSchema` promised one.
pub(crate) fn render_kind(tool: &str) -> Option<&'static str> {
    lighttrack_contract::mcp::endpoint_for_tool(tool).and_then(|e| e.render_kind)
}

/// Shape a successful tool body into an MCP result: rendered Markdown + `structuredContent` when a
/// renderer matches, else pretty JSON. `next_cursor` (paged tools) is surfaced in both.
fn render_result(name: &str, body: &Value, next_cursor: Option<&str>) -> Value {
    match render_kind(name).and_then(|k| lighttrack_render::render(k, body)) {
        Some(md) => tool_rendered(&md, body, next_cursor),
        None => {
            let mut text = serde_json::to_string_pretty(body).unwrap_or_default();
            if let Some(c) = next_cursor {
                text.push_str(&more_results_line(c));
            }
            tool_text(&text, false)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The stdio transport hosts ONE session. Before this guard a panicking handler ended it, and
    /// the agent saw its connection die mid-task with no explanation. A panic is now an in-band tool
    /// error like any other failure, and the server survives to answer the next call.
    #[test]
    fn a_panicking_handler_becomes_a_tool_error_instead_of_ending_the_session() {
        let out = guarded("lt_events", || panic!("index out of bounds: the len is 0"));
        assert_eq!(out["isError"], true);
        let text = out["content"][0]["text"].as_str().unwrap_or_default();
        assert!(text.contains("lt_events"), "{text}");
        assert!(text.contains("panicked"), "{text}");
        assert!(
            text.contains("index out of bounds"),
            "the panic's own message survives, or the report is unactionable: {text}"
        );
        assert!(
            text.contains("session is still alive"),
            "the agent must be told it can keep going: {text}"
        );

        // …and the guard is transparent when nothing goes wrong.
        let ok = guarded("lt_events", || tool_text("fine", false));
        assert_eq!(ok["isError"], false);
    }

    /// Both shapes `panic!` produces, plus the one it doesn't, so a panic is never reported as an
    /// empty reason.
    #[test]
    fn every_panic_payload_yields_a_reason() {
        assert_eq!(panic_message(&"literal"), "literal");
        assert_eq!(panic_message(&format!("formatted {}", 1)), "formatted 1");
        assert_eq!(panic_message(&42u8), "non-string panic payload");
    }

    /// A tool the contract lists but no dispatcher handles falls through to `unknown tool` at call
    /// time - listed and dead, which is what the four use-case tools were. Every listed tool is
    /// called with no arguments against a client that cannot reach any API: a routed tool fails on
    /// a missing argument or a refused connection, an unrouted one says it is unknown.
    #[test]
    fn every_listed_tool_has_a_dispatcher_arm() {
        let c = Client::for_test();
        let mut dead = Vec::new();
        for name in lighttrack_contract::mcp::tool_names() {
            let out = call_inner(&c, Writes::All, &json!({ "name": name, "arguments": {} }));
            let text = out["content"][0]["text"].as_str().unwrap_or_default();
            if text.contains("unknown tool") {
                dead.push(name);
            }
        }
        assert!(dead.is_empty(), "listed but not dispatched: {dead:?}");
    }

    /// The runtime lookup, not the declaration: every tool that advertises an `outputSchema` must
    /// resolve (through `render_kind`) to a renderer that exists, and no tool may lose a renderer
    /// it used to get by name.
    #[test]
    fn every_tool_with_an_output_schema_resolves_to_a_real_renderer() {
        let kinds: Vec<&str> = lighttrack_render::kinds().collect();
        for t in list(Writes::All)["tools"].as_array().into_iter().flatten() {
            let name = t["name"].as_str().unwrap_or_default();
            if t.get("outputSchema").is_some() {
                let k = render_kind(name)
                    .unwrap_or_else(|| panic!("'{name}' has an outputSchema but no render_kind"));
                assert!(
                    kinds.contains(&k),
                    "'{name}' resolves to missing renderer '{k}'"
                );
            }
            if kinds.contains(&name) {
                assert!(
                    render_kind(name).is_some(),
                    "'{name}' has a renderer by its own name but no render_kind: it would stop rendering"
                );
            }
        }
    }

    #[test]
    fn enqueue_job_returns_structured_content_through_the_get_job_renderer() {
        let job = json!({ "id": "j1", "kind": "benchmark", "status": "queued" });
        let out = render_result("enqueue_job", &job, None);
        assert_eq!(out["isError"], false);
        assert_eq!(out["structuredContent"]["id"], "j1", "{out}");
        assert_eq!(render_kind("enqueue_job"), Some("get_job"));
    }

    #[test]
    fn the_use_case_writer_stays_behind_the_write_gate() {
        let c = Client::for_test();
        let out = call_inner(
            &c,
            Writes::Off,
            &json!({ "name": "upsert_use_case", "arguments": {} }),
        );
        assert_eq!(out["isError"], true);
        let text = out["content"][0]["text"].as_str().unwrap_or_default();
        assert!(text.contains("writes, which are disabled"), "{text}");
        assert!(lighttrack_contract::mcp::is_write_tool("upsert_use_case"));
        for n in ["list_use_cases", "get_use_case", "use_case_coverage"] {
            assert!(!lighttrack_contract::mcp::is_write_tool(n), "{n} is a read");
        }
    }
}
