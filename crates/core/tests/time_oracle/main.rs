//! chrono as the oracle for `lighttrack_core::time` — **temporary**: this target goes away in the
//! commit that removes chrono from the workspace, and `tests/time_golden` stays as the guard.
//!
//! `LIGHTTRACK_WRITE_TIME_GOLDEN=1 cargo test -p lighttrack-core --test time_oracle` rewrites the
//! golden files from chrono. Without the variable, the test regenerates them in memory and fails if
//! a checked-in file is not exactly what chrono says, so a golden file can never hold a value that
//! was typed in by hand.

mod corpus;
mod corpus_numbers;
mod corpus_text;
mod record;
mod side_by_side;

use std::path::PathBuf;

use serde_json::Value;

fn golden_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/time_golden/data")
}

/// One entry per line: a reviewer reads a diff of one case, not a reflowed document.
fn render(v: &Value) -> String {
    fn lines(items: &[Value]) -> String {
        let body: Vec<String> = items
            .iter()
            .map(|x| serde_json::to_string(x).expect("serialize"))
            .collect();
        format!("[\n{}\n]", body.join(",\n"))
    }
    match v {
        Value::Array(items) => format!("{}\n", lines(items)),
        Value::Object(map) => {
            let parts: Vec<String> = map
                .iter()
                .map(|(k, x)| {
                    let inner = match x {
                        Value::Array(items) => lines(items),
                        other => serde_json::to_string(other).expect("serialize"),
                    };
                    format!("{}: {inner}", serde_json::to_string(k).expect("key"))
                })
                .collect();
            format!("{{\n{}\n}}\n", parts.join(",\n"))
        }
        other => format!("{other}\n"),
    }
}

fn documents() -> Vec<(&'static str, Value)> {
    vec![
        ("instants.json", record::instants()),
        ("parse.json", record::parse()),
        ("serde.json", record::serde_docs()),
        ("durations.json", record::durations()),
        ("arith.json", record::arith()),
        ("constructors.json", record::constructors()),
    ]
}

#[test]
fn golden_files_are_what_chrono_says() {
    let write = std::env::var_os("LIGHTTRACK_WRITE_TIME_GOLDEN").is_some();
    let dir = golden_dir();
    if write {
        std::fs::create_dir_all(&dir).expect("create golden dir");
    }
    for (name, doc) in documents() {
        let path = dir.join(name);
        if write {
            std::fs::write(&path, render(&doc)).expect("write golden file");
            continue;
        }
        let text = std::fs::read_to_string(&path).unwrap_or_else(|e| {
            panic!(
                "{}: {e}; run with LIGHTTRACK_WRITE_TIME_GOLDEN=1",
                path.display()
            )
        });
        let on_disk: Value = serde_json::from_str(&text).expect("golden file is JSON");
        assert!(
            on_disk == doc,
            "{name} is not what chrono says; regenerate with LIGHTTRACK_WRITE_TIME_GOLDEN=1"
        );
    }
}
