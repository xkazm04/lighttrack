//! `lt-runner try` and its attempt ledger.
//!
//! In-process: the claim rule holds the family-wise false-improvement rate at or under 5% over a
//! 40-try session with no true effect, at every suite size, and still sees a real jump. Out of
//! process: the real binary against a loopback OpenAI-compatible stub prints a verdict that fits an
//! agent's context, sends no held-out case to the model, keeps one family across description edits
//! and starts a new one (counting the reset) when a case changes.

#[allow(dead_code)]
#[path = "../src/ledger.rs"]
mod ledger;

use std::collections::{BTreeMap, HashMap};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};

// ---- the claim rule under the null ----------------------------------------------------------

/// splitmix64: a seeded stream with no dependency.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        ((z ^ (z >> 31)) >> 11) as f64 / (1u64 << 53) as f64
    }
}

/// The share of `seeds` sessions of `tries` tries in which any try claims `improved`, when every
/// try draws each case's pass from the same fixed per-case rate (no description edit helps).
fn false_claim_rate(rates: &dyn Fn(&mut Rng) -> Vec<f64>, seeds: u64, tries: u32) -> f64 {
    let mut false_claims = 0;
    for seed in 0..seeds {
        let mut rng = Rng(seed * 7919 + 1);
        let p = rates(&mut rng);
        let ids: Vec<String> = (0..p.len()).map(|i| format!("c{i:03}")).collect();
        let mut prev: Option<BTreeMap<String, u8>> = None;
        let mut claimed = false;
        for k in 1..=tries {
            let cur: BTreeMap<String, u8> = ids
                .iter()
                .zip(&p)
                .map(|(id, pi)| (id.clone(), u8::from(rng.next() < *pi)))
                .collect();
            claimed |= ledger::claim(prev.as_ref(), &cur, k, tries).claim == "improved";
            prev = Some(cur);
        }
        false_claims += u32::from(claimed);
    }
    f64::from(false_claims) / seeds as f64
}

#[test]
fn a_session_with_no_true_effect_claims_improved_at_most_5_percent_of_the_time() {
    for n in [6usize, 12, 20, 40] {
        let coin = move |_: &mut Rng| vec![0.5; n];
        let mixed = move |r: &mut Rng| (0..n).map(|_| 0.1 + 0.8 * r.next()).collect();
        for (shape, rates) in [
            ("p=0.5", &coin as &dyn Fn(&mut Rng) -> Vec<f64>),
            ("p~U(.1,.9)", &mixed),
        ] {
            let rate = false_claim_rate(rates, 2_000, 40);
            eprintln!("null n={n} {shape}: false-claim rate {rate}");
            assert!(
                rate <= 0.05,
                "n={n} {shape}: {rate} of null sessions claimed improved"
            );
        }
    }
}

#[test]
fn a_real_jump_is_claimed_within_budget_and_refused_past_it() {
    let ids = |v: u8| -> BTreeMap<String, u8> { (0..20).map(|i| (format!("c{i}"), v)).collect() };
    let c = ledger::claim(Some(&ids(0)), &ids(1), 2, 40);
    assert_eq!((c.claim, c.verdict), ("improved", "improved"));
    assert_eq!(c.delta, Some(1.0));
    assert!((c.alpha_used - 0.05 / 40.0).abs() < 1e-12);
    assert_eq!(
        ledger::claim(Some(&ids(0)), &ids(1), 41, 40).claim,
        "refused"
    );
    assert_eq!(ledger::claim(None, &ids(1), 1, 40).verdict, "first");
    assert_eq!(
        ledger::claim(Some(&ids(1)), &ids(0), 3, 40).verdict,
        "exploratory_loss"
    );
}

// ---- the binary, against a stub model -------------------------------------------------------

#[derive(Default)]
struct Stub {
    /// `false` calls the expected tool; `true` answers every request with the inventory tool.
    wrong_tool: bool,
    expected: HashMap<String, Value>,
    inputs: Vec<String>,
}

fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/mcp")
}

fn answer(st: &mut Stub, body: &Value) -> Value {
    let input = body["messages"]
        .as_array()
        .and_then(|m| m.iter().rev().find(|m| m["role"] == "user"))
        .and_then(|m| m["content"].as_str())
        .unwrap_or_default()
        .to_string();
    st.inputs.push(input.clone());
    let calls = st.expected.get(&input).cloned().unwrap_or(json!([]));
    let message = match calls.as_array().and_then(|c| c.first()) {
        None => json!({ "role": "assistant", "content": "Only pet shop questions, sorry." }),
        Some(call) => {
            let (name, args) = if st.wrong_tool {
                (json!("petstore_get_inventory"), json!({}))
            } else {
                let args: serde_json::Map<String, Value> = call["args"]
                    .as_object()
                    .into_iter()
                    .flatten()
                    .map(|(k, c)| (k.clone(), c["eq"].clone()))
                    .collect();
                (call["name"].clone(), Value::Object(args))
            };
            json!({ "role": "assistant", "content": null, "tool_calls": [{
                "id": "call_1", "type": "function",
                "function": { "name": name, "arguments": args.to_string() },
            }]})
        }
    };
    json!({
        "id": "chatcmpl-stub", "model": body["model"],
        "choices": [{ "index": 0, "message": message, "finish_reason": "stop" }],
        "usage": { "prompt_tokens": 40, "completion_tokens": 12, "total_tokens": 52 },
    })
}

fn serve(state: Arc<Mutex<Stub>>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let base = format!("http://{}", listener.local_addr().expect("addr"));
    std::thread::spawn(move || {
        for mut conn in listener.incoming().flatten() {
            let state = state.clone();
            std::thread::spawn(move || {
                let (mut buf, mut chunk) = (Vec::new(), [0u8; 8192]);
                let body = loop {
                    let Ok(n) = conn.read(&mut chunk) else { return };
                    if n == 0 {
                        return;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                    let Some(end) = buf.windows(4).position(|w| w == b"\r\n\r\n") else {
                        continue;
                    };
                    let head = String::from_utf8_lossy(&buf[..end]).to_ascii_lowercase();
                    let len = head
                        .lines()
                        .find_map(|l| l.strip_prefix("content-length:"))
                        .and_then(|v| v.trim().parse::<usize>().ok())
                        .unwrap_or(0);
                    if buf.len() >= end + 4 + len {
                        break buf[end + 4..end + 4 + len].to_vec();
                    }
                };
                let body: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
                let out = answer(&mut state.lock().unwrap(), &body).to_string();
                let _ = write!(
                    conn,
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{out}",
                    out.len()
                );
            });
        }
    });
    base
}

/// A scratch copy of the petstore suite: the spec, catalog and cases sit side by side so a test
/// can edit any of them.
fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("lt-try-{}-{tag}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("scratch dir");
    for f in [
        "lighttrack.petstore.yml",
        "catalog.petstore.json",
        "cases.petstore.jsonl",
    ] {
        std::fs::copy(fixtures().join(f), dir.join(f)).expect("copy fixture");
    }
    dir
}

fn rewrite(path: &Path, from: &str, to: &str) {
    let text = std::fs::read_to_string(path).expect("read");
    assert!(text.contains(from), "{} lacks {from:?}", path.display());
    std::fs::write(path, text.replacen(from, to, 1)).expect("write");
}

/// One `lt-runner try`; returns the verdict and the inputs the model saw.
fn try_once(dir: &Path, wrong_tool: bool) -> (Value, String, Vec<String>) {
    let mut st = Stub {
        wrong_tool,
        ..Stub::default()
    };
    let cases = std::fs::read_to_string(dir.join("cases.petstore.jsonl")).expect("cases");
    for line in cases.lines().filter(|l| !l.trim().is_empty()) {
        let c: Value = serde_json::from_str(line).expect("case line");
        let input = c["input"].as_str().expect("input").to_string();
        st.expected.insert(input, c["expected"]["calls"].clone());
    }
    let state = Arc::new(Mutex::new(st));
    let base = serve(state.clone());
    let out = Command::new(env!("CARGO_BIN_EXE_lt-runner"))
        .current_dir(dir)
        .env_remove("LIGHTTRACK_KEY")
        .env("OPENAI_API_KEY", "test-key-not-real")
        .env("LIGHTTRACK_OPENAI_BASE", &base)
        // No API: a try never talks to LightTrack, so an unreachable base must not matter.
        .args(["--base", "http://127.0.0.1:9", "try", "--json", "--spec"])
        .arg(dir.join("lighttrack.petstore.yml"))
        .output()
        .expect("spawn lt-runner");
    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
    assert!(
        out.status.success(),
        "try exited {:?}\nstdout:\n{stdout}\nstderr:\n{}",
        out.status.code(),
        String::from_utf8_lossy(&out.stderr)
    );
    let verdict: Value = serde_json::from_str(&stdout).expect("the verdict is one JSON line");
    let inputs = std::mem::take(&mut state.lock().unwrap().inputs);
    (verdict, stdout, inputs)
}

fn ledger_lines(dir: &Path) -> Vec<Value> {
    let path = dir.join(".lighttrack/attempts/petstore-tools.jsonl");
    std::fs::read_to_string(path)
        .expect("ledger")
        .lines()
        .map(|l| serde_json::from_str(l).expect("ledger line"))
        .collect()
}

#[test]
fn try_runs_dev_cases_only_keeps_its_family_and_counts_resets() {
    let dir = scratch("family");
    let held_out: Vec<String> = std::fs::read_to_string(dir.join("cases.petstore.jsonl"))
        .expect("cases")
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .filter(|c| c["holdout"] == true)
        .map(|c| c["input"].as_str().unwrap_or_default().to_string())
        .collect();
    assert_eq!(held_out.len(), 3);

    // 1: the first try of a family is exploratory, and only the nine dev cases reach the model.
    let (v1, raw, inputs) = try_once(&dir, false);
    assert!(raw.len() <= 1_600, "{} chars: {raw}", raw.len());
    assert_eq!(inputs.len(), 9, "{inputs:?}");
    assert!(inputs.iter().all(|i| !held_out.contains(i)), "{inputs:?}");
    assert_eq!(
        (v1["attempt"].as_u64(), v1["budget"].as_u64()),
        (Some(1), Some(20))
    );
    assert_eq!(v1["targets"][0]["verdict"], "first", "{v1}");
    assert_eq!(v1["targets"][0]["pass"], 1.0);
    assert_eq!(v1["resets"], 0);
    assert_eq!(v1["tier"], "dev");
    assert_eq!(
        v1["cost"]["api_usd"].as_f64().map(|c| c > 0.0),
        Some(true),
        "{v1}"
    );
    assert!(v1.get("errored").is_none(), "{v1}");

    // 2: a worse model is a loss, named by its confusion and its failing ids.
    let (v2, raw, _) = try_once(&dir, true);
    assert!(raw.len() <= 1_600, "{} chars: {raw}", raw.len());
    assert_eq!(v2["attempt"], 2);
    assert_eq!(v2["family"], v1["family"]);
    assert_eq!(v2["targets"][0]["verdict"], "exploratory_loss", "{v2}");
    assert_eq!(v2["confusions"][0]["chose"], "petstore_get_inventory");
    // Seven fail: the negative and the inventory request still pass with the inventory tool.
    assert_eq!(v2["failing"].as_array().map(Vec::len), Some(7), "{v2}");
    let ci = &v2["targets"][0]["ci95"];
    assert!(
        ci[0].as_f64() >= Some(-1.0) && ci[1].as_f64() < Some(0.0),
        "{v2}"
    );

    // 3: editing a description is the work a family exists for, so it stays one family; seven
    // cases recovering is a gain but not, at alpha/20, a claim.
    rewrite(
        &dir.join("catalog.petstore.json"),
        "\"description\": \"",
        "\"description\": \"Edited. ",
    );
    let (v3, _, _) = try_once(&dir, false);
    assert_eq!(v3["family"], v1["family"], "{v3}");
    assert_eq!(v3["attempt"], 3);
    assert_eq!(v3["targets"][0]["verdict"], "exploratory_gain", "{v3}");
    assert_eq!(v3["resets"], 0);

    // 4: editing a case changes what is measured: a new family, counted as a reset.
    rewrite(
        &dir.join("cases.petstore.jsonl"),
        "Which pets have already been sold?",
        "Which pets did we already sell?",
    );
    let (v4, _, _) = try_once(&dir, false);
    assert_ne!(v4["family"], v1["family"], "{v4}");
    assert_eq!(v4["attempt"], 1);
    assert_eq!(v4["resets"], 1);
    assert_eq!(v4["targets"][0]["verdict"], "first");

    let lines = ledger_lines(&dir);
    assert_eq!(lines.len(), 4);
    assert!(lines.iter().all(|l| l["schema"] == "lighttrack-attempt/1"));
    assert_eq!(
        lines[1]["per_case"]["pet-009"], 1,
        "the negative still passes"
    );
    assert!(
        lines[1]["per_case"].get("pet-010").is_none(),
        "no holdout id in the ledger"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
