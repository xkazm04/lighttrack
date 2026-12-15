//! `.claude-plugin/marketplace.json` bundles the MCP-builder skill with `lt-mcp`. Nothing in the
//! build reads that file, so these tests do: what it names exists, the server starts the way it says
//! and is read-only, and no key is in it.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::{json, Value};

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn plugin() -> Value {
    let path = repo_root().join(".claude-plugin/marketplace.json");
    let text = std::fs::read_to_string(&path).expect("read marketplace.json");
    let market: Value = serde_json::from_str(&text).expect("marketplace.json is JSON");
    let plugins = market["plugins"].as_array().expect("plugins");
    assert_eq!(plugins.len(), 1, "one plugin: the skill with its server");
    plugins[0].clone()
}

/// The server's `env` as Claude Code would fill it when the user accepts every default.
fn env_with_defaults(plugin: &Value) -> BTreeMap<String, String> {
    let options = plugin["userConfig"].as_object().expect("userConfig");
    let env = plugin["mcpServers"]["lighttrack"]["env"]
        .as_object()
        .expect("env");
    env.iter()
        .map(|(name, value)| {
            let value = value.as_str().expect("env values are strings");
            let option = value
                .strip_prefix("${user_config.")
                .and_then(|rest| rest.strip_suffix('}'))
                .unwrap_or_else(|| panic!("{name} is a literal, not an option: {value}"));
            let default = options
                .get(option)
                .unwrap_or_else(|| panic!("{name} uses `{option}`, which userConfig lacks"))
                ["default"]
                .as_str()
                .unwrap_or_else(|| panic!("option `{option}` has no default"));
            (name.clone(), default.to_string())
        })
        .collect()
}

#[test]
fn the_source_is_the_skill_the_entry_is_named_after() {
    let plugin = plugin();
    let source = plugin["source"].as_str().expect("a relative source");
    assert!(source.starts_with("./"), "relative to the root: {source}");
    let skill = std::fs::read_to_string(repo_root().join(source).join("SKILL.md"))
        .expect("SKILL.md at the plugin's root");
    let name = skill
        .lines()
        .find_map(|l| l.strip_prefix("name: "))
        .expect("the skill's name");
    assert_eq!(plugin["name"], name);
}

#[test]
fn the_server_starts_as_the_entry_says_and_every_tool_is_read_only() {
    let plugin = plugin();
    let server = &plugin["mcpServers"]["lighttrack"];
    assert_eq!(server["command"], "lt-mcp");
    assert_eq!(server["args"], json!([]));

    let mut child = Command::new(env!("CARGO_BIN_EXE_lt-mcp"))
        .env_remove("LIGHTTRACK_MCP_ALLOW_WRITES")
        .envs(env_with_defaults(&plugin))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn lt-mcp");
    let mut stdin = child.stdin.take().expect("stdin");
    writeln!(
        stdin,
        "{}",
        json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"})
    )
    .expect("write");
    drop(stdin);
    let mut line = String::new();
    BufReader::new(child.stdout.take().expect("stdout"))
        .read_line(&mut line)
        .expect("a reply");
    child.wait().expect("exit");

    let reply: Value = serde_json::from_str(&line).expect("a JSON-RPC reply");
    let tools = reply["result"]["tools"].as_array().expect("tools");
    assert!(!tools.is_empty());
    for tool in tools {
        assert_eq!(
            tool["annotations"]["readOnlyHint"],
            json!(true),
            "{}",
            tool["name"]
        );
    }
}

/// A plugin that could be switched to writes at install time would turn a deliberate operator act
/// into a checkbox, and a key typed into this file would be public.
#[test]
fn the_entry_sets_only_the_url_and_the_key_and_the_key_is_sensitive_and_empty() {
    let plugin = plugin();
    let env = env_with_defaults(&plugin);
    let names: Vec<&str> = env.keys().map(String::as_str).collect();
    assert_eq!(names, ["LIGHTTRACK_KEY", "LIGHTTRACK_URL"]);
    assert_eq!(env["LIGHTTRACK_KEY"], "");
    assert_eq!(
        plugin["userConfig"]["lighttrack_key"]["sensitive"],
        json!(true)
    );
}
