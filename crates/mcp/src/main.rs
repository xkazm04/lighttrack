//! `lt-mcp` — a Model Context Protocol server exposing LightTrack to Claude Code / agents.
//!
//! Transport: MCP stdio = newline-delimited JSON-RPC 2.0 on stdin/stdout. Every byte on stdout is
//! protocol; all diagnostics go to stderr. The server is a thin HTTP client of the LightTrack API
//! (so it works locally today and against Cloud Run later). It never touches the DB and cannot crash
//! the API process: read tools are side-effect-free; writes go through the validated API.
//!
//! Tools live in `read` (data gathering, always available) and `write` (enqueue runs + creates).
//! Writes are OFF by default — set `LIGHTTRACK_MCP_ALLOW_WRITES=1` to expose state-changing tools.
//!
//! Env: LIGHTTRACK_URL (default http://127.0.0.1:8787), LIGHTTRACK_KEY (admin or project key),
//!      LIGHTTRACK_MCP_ALLOW_WRITES (1/true/yes/on enables writes).

mod client;
mod errors;
mod prompts;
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

fn main() {
    let client = Client::from_env();
    let allow_writes = env_flag("LIGHTTRACK_MCP_ALLOW_WRITES");
    eprintln!(
        "lt-mcp v{} started (base={}, mode={})",
        env!("CARGO_PKG_VERSION"),
        client.base(),
        if allow_writes {
            "read+write"
        } else {
            "read-only"
        },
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
        server::handle_line(&client, allow_writes, &line, &mut out);
    }
}

fn env_flag(key: &str) -> bool {
    std::env::var(key)
        .map(|v| {
            matches!(
                v.trim().to_ascii_lowercase().as_str(),
                "1" | "true" | "yes" | "on"
            )
        })
        .unwrap_or(false)
}
