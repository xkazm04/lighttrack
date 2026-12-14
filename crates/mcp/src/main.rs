//! `lt-mcp` — a Model Context Protocol server exposing LightTrack to Claude Code / agents.
//!
//! Transport: MCP stdio = newline-delimited JSON-RPC 2.0 on stdin/stdout. Every byte on stdout is
//! protocol; all diagnostics go to stderr. The server is a thin HTTP client of the LightTrack API
//! (so it works locally today and against Cloud Run later). It never touches the DB and cannot crash
//! the API process: read tools are side-effect-free; writes go through the validated API.
//!
//! Tools live in `read` (data gathering, always available) and `write` (enqueue runs + creates).
//! Writes are OFF by default — set `LIGHTTRACK_MCP_ALLOW_WRITES=1` to expose state-changing tools,
//! or `=operate` to expose only the ones an operate key may call (start a benchmark, start a
//! replay) and none that writes ground truth.
//!
//! Env: LIGHTTRACK_URL (default http://127.0.0.1:8787), LIGHTTRACK_KEY (admin or project key),
//!      LIGHTTRACK_MCP_ALLOW_WRITES (1/true/yes/on enables writes; `operate` enables the
//!      operate-key tools only).

mod client;
mod errors;
mod prompts;
#[cfg(test)]
mod prompts_catalog_tests;
mod prompts_operator;
mod prompts_tools;
mod read;
mod relay_tools;
mod resources;
mod rpc;
mod schemas;
mod server;
mod tool_contract;
mod tools;
mod use_case_tools;
mod write;

use std::io::{self, BufRead};

use client::Client;
use lighttrack_contract::mcp::Writes;

fn main() {
    let client = Client::from_env();
    let writes = Writes::parse(&std::env::var("LIGHTTRACK_MCP_ALLOW_WRITES").unwrap_or_default());
    eprintln!(
        "lt-mcp v{} started (base={}, mode={})",
        env!("CARGO_PKG_VERSION"),
        client.base(),
        writes.as_str(),
    );

    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut out = stdout.lock();

    for line in stdin.lock().lines() {
        let line = match line {
            Ok(l) => l,
            Err(e) => {
                eprintln!("stdin read error: {e}");
                break;
            }
        };
        if line.trim().is_empty() {
            continue;
        }
        server::handle_line(&client, writes, &line, &mut out);
    }
}
