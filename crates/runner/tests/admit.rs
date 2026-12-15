//! The case-admission lock as a user meets it: the real binary over a scratch copy of the petstore
//! suite, and a mock model that picks the right tool for one request only once the catalog's
//! description says so. `spec check` refuses the regression case until `spec admit` has proved it.

mod stub;

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::{json, Value};

const ASK: &str = "Which animals could a family take home today?";
const FIX: &str = "Lists the pets a family could take home. ";

/// The stub model. It answers `pet-001` correctly whatever the catalog, and [`ASK`] correctly only
/// when some tool's description carries the fix.
fn model(body: &Value) -> Value {
    let user = body["messages"].as_array().and_then(|m| m.last());
    let input = user.and_then(|m| m["content"].as_str()).unwrap_or_default();
    let fixed = body["tools"].to_string().contains(FIX.trim());
    let right = input != ASK || fixed;
    let (name, args) = if right {
        ("petstore_find_pets", json!({ "status": "available" }))
    } else {
        ("petstore_get_inventory", json!({}))
    };
    json!({
        "id": "chatcmpl-stub", "model": body["model"],
        "choices": [{ "index": 0, "finish_reason": "tool_calls", "message": {
            "role": "assistant", "content": null, "tool_calls": [{ "id": "c1", "type": "function",
                "function": { "name": name, "arguments": args.to_string() } }],
        } }],
        "usage": { "prompt_tokens": 40, "completion_tokens": 12, "total_tokens": 52 },
    })
}

struct Suite {
    dir: PathBuf,
    base: String,
    log: stub::Log,
}

impl Suite {
    /// The petstore suite with a fixed catalog, the catalog it was fixed from beside it, and a
    /// regression case for the failure.
    fn new(tag: &str) -> Suite {
        let fixtures = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/mcp");
        let dir = std::env::temp_dir().join(format!("lt-admit-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("scratch dir");
        let read = |f: &str| std::fs::read_to_string(fixtures.join(f)).expect("fixture");
        let write = |f: &str, text: &str| std::fs::write(dir.join(f), text).expect("write");
        write("lighttrack.petstore.yml", &read("lighttrack.petstore.yml"));
        let catalog = read("catalog.petstore.json");
        write("before.json", &catalog);
        let mut fixed: Value = serde_json::from_str(&catalog).expect("catalog");
        let tools = fixed["tools"].as_array_mut().expect("tools");
        let find = tools.iter_mut().find(|t| t["name"] == "petstore_find_pets");
        let find = find.expect("petstore_find_pets");
        find["description"] = json!(format!("{FIX}{}", find["description"].as_str().unwrap()));
        write("catalog.petstore.json", &fixed.to_string());
        let case = json!({ "id": "pet-900", "input": ASK, "fixes": "tc-4471", "expected": { "calls": [
            { "name": "petstore_find_pets", "args": { "status": { "eq": "available" } } }] } });
        let cases = read("cases.petstore.jsonl");
        write(
            "cases.petstore.jsonl",
            &format!("{}\n{case}\n", cases.trim_end()),
        );
        let (base, log) = stub::serve(|r| Some(model(&r.body)));
        Suite { dir, base, log }
    }

    fn run(&self, args: &[&str]) -> (i32, String, String) {
        let out: Output = Command::new(env!("CARGO_BIN_EXE_lt-runner"))
            .current_dir(&self.dir)
            .env_remove("LIGHTTRACK_KEY")
            .env("OPENAI_API_KEY", "test-key-not-real")
            .env("LIGHTTRACK_OPENAI_BASE", &self.base)
            // Nothing here talks to LightTrack, so an unreachable base must not matter.
            .args(["--base", "http://127.0.0.1:9"])
            .args(args)
            .args(["--spec", "lighttrack.petstore.yml"])
            .output()
            .expect("spawn lt-runner");
        let text = |b: &[u8]| String::from_utf8_lossy(b).to_string();
        (
            out.status.code().unwrap_or(-1),
            text(&out.stdout),
            text(&out.stderr),
        )
    }

    fn admit(&self, case: &str, before: &str) -> (i32, Value, String) {
        let (code, out, err) = self.run(&["spec", "admit", "--case", case, "--before", before]);
        (code, serde_json::from_str(&out).unwrap_or(Value::Null), err)
    }

    /// Requests the model got since the last call; nothing else is ever asked.
    fn asked(&self) -> usize {
        let log = std::mem::take(&mut *self.log.lock().unwrap());
        let chat = |r: &stub::Request| r.method == "POST" && r.path.ends_with("/chat/completions");
        assert!(log.iter().all(chat), "{log:?}");
        log.len()
    }

    fn ledger(&self) -> Vec<Value> {
        let path = self.dir.join(".lighttrack/attempts/petstore-tools.jsonl");
        let text = std::fs::read_to_string(path).unwrap_or_default();
        let lines = text.lines();
        lines
            .map(|l| serde_json::from_str(l).expect("a ledger line"))
            .collect()
    }
}

impl Drop for Suite {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn rewrite(path: &Path, from: &str, to: &str) {
    let text = std::fs::read_to_string(path).expect("read");
    assert!(text.contains(from), "{} lacks {from:?}", path.display());
    std::fs::write(path, text.replacen(from, to, 1)).expect("write");
}

#[test]
fn a_regression_case_is_locked_out_until_it_is_proved_on_both_catalogs() {
    let s = Suite::new("lock");
    // Unproved: the mutation check alone is satisfied, the regression case is not.
    let (code, out, _) = s.run(&["spec", "check"]);
    assert_eq!(code, 4, "{out}");
    assert!(
        out.contains("regression pet-900 (tc-4471): NOT ADMITTED"),
        "{out}"
    );
    assert_eq!(s.asked(), 0, "the check asks no model");

    let (code, v, err) = s.admit("pet-900", "before.json");
    assert_eq!(code, 0, "{v}\n{err}");
    assert_eq!(s.asked(), 6, "three answers on each catalog");
    assert_eq!(
        (&v["admitted"], &v["try"]),
        (&json!(true), &json!(1)),
        "{v}"
    );
    let t = &v["targets"][0];
    assert_eq!(t["before"]["passed"], 0, "{v}");
    assert_eq!(
        t["before"]["called"],
        json!(vec!["petstore_get_inventory"; 3])
    );
    assert_eq!(
        (&t["after"]["passed"], &t["after"]["of"]),
        (&json!(3), &json!(3))
    );
    let lines = s.ledger();
    assert_eq!(lines.len(), 1);
    let l = &lines[0];
    assert_eq!(l["schema"], "lighttrack-admission/1");
    assert_eq!(
        (&l["fixes"], &l["verdict"]),
        (&json!("tc-4471"), &json!("admitted"))
    );
    assert_ne!(
        l["before"]["catalog"], l["after"]["catalog"],
        "both catalogs are named"
    );

    let (code, out, _) = s.run(&["spec", "check", "--report", "check.json"]);
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains("regression pet-900 (tc-4471): ok, admitted on try 1"),
        "{out}"
    );
    let report = std::fs::read_to_string(s.dir.join("check.json")).expect("report");
    let report: Value = serde_json::from_str(&report).expect("report JSON");
    assert_eq!(report["admissions"][0]["admitted"], true, "{report}");

    // A try reads the same ledger and is not confused by the line that is not a try.
    let (code, out, err) = s.run(&["try", "--json"]);
    assert_eq!(code, 0, "{err}");
    let v: Value = serde_json::from_str(&out).expect("a verdict");
    assert_eq!((&v["attempt"], &v["resets"]), (&json!(1), &json!(0)), "{v}");

    // The proof is of the case as it was; rewriting it needs another.
    rewrite(
        &s.dir.join("cases.petstore.jsonl"),
        ASK,
        "Which pets can we take home?",
    );
    let (code, out, _) = s.run(&["spec", "check"]);
    assert_eq!(code, 4, "{out}");
    assert!(out.contains("changed since it was admitted"), "{out}");
}

#[test]
fn a_case_that_passed_all_along_is_refused_and_the_refusal_is_recorded() {
    let s = Suite::new("refuse");
    let (code, v, err) = s.admit("pet-001", "before.json");
    assert_eq!(code, 4, "{v}");
    assert_eq!(v["admitted"], false);
    assert_eq!(v["targets"][0]["verdict"], "passes_before", "{v}");
    assert!(
        v["next"].as_str().unwrap().contains("does not reproduce"),
        "{v}"
    );
    assert!(err.contains("the case has no `fixes`"), "{err}");
    assert_eq!(s.ledger().len(), 1, "a refusal is on the record too");
    assert_eq!(s.admit("pet-001", "before.json").1["try"], 2);
    s.asked();

    // No fix between the catalogs, or no such case: refused before any call.
    let (code, _, err) = s.admit("pet-900", "catalog.petstore.json");
    assert_eq!(code, 1);
    assert!(err.contains("there is no fix to prove"), "{err}");
    let (code, _, err) = s.admit("pet-999", "before.json");
    assert_eq!(code, 1);
    assert!(err.contains("no case with id `pet-999`"), "{err}");
    assert_eq!(s.asked(), 0);
}
