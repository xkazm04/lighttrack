//! `lt-runner spec fairness` as a user meets it: the real binary over a scratch spec, and a stub that
//! plays both models. `--from-trials` runs against the same stub to prove it asks it nothing.

mod stub;

use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Command;
use std::sync::Mutex;

use serde_json::{json, Value};

struct Bench {
    dir: PathBuf,
    base: String,
    log: stub::Log,
}

const HEAD: &str = "name: fair\nrubric:\n  dimensions: [ { key: ok, kind: exact, weight: 1 } ]\n";

impl Bench {
    /// Five cases and two endpoints. The case's input says how each side does on it: the target
    /// passes `mid` every other time, `easy` always and the rest never; the reference fails only
    /// `broken`; `crash` gives the target an answer nobody can read.
    fn new(tag: &str) -> Bench {
        let calls: Mutex<HashMap<String, u32>> = Mutex::default();
        let (base, log) = stub::serve(move |r| {
            let input = r.body["input"].as_str().unwrap_or_default().to_string();
            let nth = {
                let mut c = calls.lock().unwrap();
                let n = c.entry(format!("{} {input}", r.path)).or_insert(0);
                *n += 1;
                *n
            };
            let right = match (r.path.as_str(), input.as_str()) {
                ("/target", "crash") => return Some(json!({ "unexpected": true })),
                ("/target", "mid") => nth % 2 == 0,
                ("/target", i) => i == "easy",
                ("/reference", i) => i != "broken",
                _ => return None,
            };
            Some(json!({ "output": if right { "yes" } else { "no" }, "cost_usd": 0.01 }))
        });
        let dir = std::env::temp_dir().join(format!("lt-fairness-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("scratch dir");
        let b = Bench { dir, base, log };
        let cases: String = ["mid", "easy", "far", "broken"]
            .map(|c| format!("  - {{ id: {c}, input: {c}, expected: \"yes\" }}\n"))
            .concat();
        b.write("spec.yml", &b.spec(&cases));
        b.write(
            "crash.yml",
            &b.spec("  - { id: crash, input: crash, expected: \"yes\" }\n  - { id: mid, input: mid, expected: \"yes\" }\n"),
        );
        b
    }

    fn spec(&self, cases: &str) -> String {
        let base = &self.base;
        format!(
            "{HEAD}targets:\n  - {{ label: small, http: \"{base}/target\" }}\n  - {{ label: big, http: \"{base}/reference\" }}\ncases:\n{cases}"
        )
    }

    fn write(&self, name: &str, text: &str) {
        std::fs::write(self.dir.join(name), text).expect("write");
    }

    fn read(&self, name: &str) -> String {
        std::fs::read_to_string(self.dir.join(name)).expect("read")
    }

    fn json(&self, name: &str) -> Value {
        serde_json::from_str(&self.read(name)).expect("json")
    }

    /// Every address the binary could call is the stub's, so an unexpected call is a logged one.
    fn run(&self, global: &[&str], args: &[&str]) -> (i32, String, String) {
        let out = Command::new(env!("CARGO_BIN_EXE_lt-runner"))
            .current_dir(&self.dir)
            .env_remove("LIGHTTRACK_KEY")
            .env_remove("ANTHROPIC_API_KEY")
            .env("OPENAI_API_KEY", "test-key-not-real")
            .env("LIGHTTRACK_OPENAI_BASE", &self.base)
            .args(["--base", &self.base, "--claude-bin", "no-such-claude"])
            .args(global)
            .args(["spec", "fairness"])
            .args(args)
            .output()
            .expect("spawn lt-runner");
        let text = |b: &[u8]| String::from_utf8_lossy(b).to_string();
        (
            out.status.code().unwrap_or(-1),
            text(&out.stdout),
            text(&out.stderr),
        )
    }

    fn asked(&self) -> Vec<stub::Request> {
        std::mem::take(&mut *self.log.lock().unwrap())
    }
}

impl Drop for Bench {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

const PAIR: [&str; 4] = ["--target", "small", "--reference", "big"];

fn live<'a>(spec: &'a str, more: &[&'a str]) -> Vec<&'a str> {
    [&["--spec", spec][..], &PAIR[..], more].concat()
}

#[test]
fn a_live_run_gives_each_case_its_verdict_and_changes_nothing() {
    let b = Bench::new("live");
    let before = b.read("spec.yml");
    let (code, out, err) = b.run(&[], &live("spec.yml", &["--report", "r.json"]));
    assert_eq!(code, 0, "{out}\n{err}");
    let asked = b.asked();
    assert_eq!(asked.len(), 4 * 2 * 8, "8 trials per side of 4 cases");
    assert!(
        asked
            .iter()
            .all(|r| r.method == "POST" && (r.path == "/target" || r.path == "/reference")),
        "nothing is posted to LightTrack"
    );
    let r = b.json("r.json");
    assert_eq!(r["schema"], "lighttrack-spec-fairness/1");
    assert_eq!(r["status"], "complete");
    let got: Vec<(&str, &str, u64, u64)> = r["cases"]
        .as_array()
        .expect("cases")
        .iter()
        .map(|c| {
            (
                c["case"].as_str().unwrap(),
                c["verdict"].as_str().unwrap(),
                c["target_passes"].as_u64().unwrap(),
                c["reference_passes"].as_u64().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        got,
        [
            ("mid", "fair", 4, 8),
            ("easy", "too_easy", 8, 8),
            ("far", "out_of_reach", 0, 8),
            ("broken", "suspect", 0, 0),
        ]
    );
    assert_eq!(r["spent"]["paid_usd"], 0.64, "{r}");
    assert!(out.contains("trials per side: 8") && out.contains("Small counts are unstable"));
    // Report only: the spec is byte for byte what it was, and no grade is offered.
    assert_eq!(b.read("spec.yml"), before);
    assert!(!r.to_string().contains("difficulty"));
}

#[test]
fn the_ceiling_stops_the_run_as_partial_and_unasked_cases_are_not_failures() {
    let b = Bench::new("ceiling");
    // A cent a call and 16 calls a case: the ceiling lands inside the second case.
    let (code, out, _) = b.run(
        &["--jobs", "1", "--max-cost", "0.2"],
        &live("spec.yml", &["--report", "r.json"]),
    );
    assert_eq!(code, 4, "{out}");
    assert_eq!(b.asked().len(), 20);
    let r = b.json("r.json");
    assert_eq!(r["status"], "partial");
    let stopped = r["stopped"].as_str().expect("why it stopped");
    assert!(
        stopped.contains("--max-cost") && stopped.contains("44 trial(s)"),
        "{stopped}"
    );
    let verdicts: Vec<&str> = r["cases"]
        .as_array()
        .expect("every case is still listed")
        .iter()
        .map(|c| c["verdict"].as_str().unwrap())
        .collect();
    assert_eq!(verdicts, ["fair", "unmeasured", "unmeasured", "unmeasured"]);
    assert!(out.contains("PARTIAL"), "{out}");
}

#[test]
fn a_crashed_trial_is_named_and_never_counted_as_a_failure() {
    let b = Bench::new("crash");
    let (code, out, _) = b.run(
        &["--jobs", "1"],
        &live("crash.yml", &["--report", "r.json"]),
    );
    assert_eq!(code, 4, "{out}");
    let r = b.json("r.json");
    let c = &r["cases"][0];
    assert_eq!(c["verdict"], "unmeasured");
    assert_eq!(
        (&c["target_passes"], &c["target_trials"]),
        (&json!(0), &json!(0))
    );
    assert_eq!(r["crashed"][0]["case"], "crash");
    assert_eq!(r["crashed"][0]["side"], "target");
    assert!(
        out.contains("crashed, not counted: 1 target trial(s) of crash"),
        "{out}"
    );
    // The case was already lost, so its other 15 trials were not paid for; the next case ran whole.
    let asked = b.asked();
    let of = |i: &str| asked.iter().filter(|r| r.body["input"] == i).count();
    assert_eq!((of("crash"), of("mid")), (1, 16));
    assert_eq!(r["cases"][1]["verdict"], "fair");
}

#[test]
fn from_trials_is_deterministic_and_calls_nothing() {
    let b = Bench::new("recorded");
    let rows = |case: &str, side: &str, passes: u32| -> String {
        (0..4)
            .map(|i| {
                format!(
                    "{}\n",
                    json!({ "case": case, "side": side, "pass": i < passes })
                )
            })
            .collect()
    };
    b.write(
        "t.jsonl",
        &(rows("x", "target", 1)
            + &rows("x", "reference", 4)
            + &rows("w", "target", 4)
            + &rows("w", "reference", 4)),
    );
    let args = |report: &'static str| {
        let band = [
            "--trials",
            "4",
            "--target-band",
            "1-2",
            "--reference-min",
            "3",
        ];
        [
            &["--from-trials", "t.jsonl", "--report", report][..],
            &band[..],
        ]
        .concat()
    };
    let (code, first, err) = b.run(&[], &args("a.json"));
    assert_eq!(code, 0, "{first}\n{err}");
    let (_, second, _) = b.run(&["--jobs", "1"], &args("b.json"));
    assert_eq!(first, second);
    assert_eq!(b.read("a.json"), b.read("b.json"));
    let r = b.json("a.json");
    assert_eq!(r["cases"][0]["verdict"], "fair");
    assert_eq!(r["cases"][1]["verdict"], "too_easy");
    assert!(
        r.get("spent").is_none(),
        "nothing was spent, so nothing is said to be"
    );
    // A band left at its default does not fit 4 trials, and more trials than stated are refused.
    let (code, _, err) = b.run(&[], &["--from-trials", "t.jsonl", "--trials", "4"]);
    assert_eq!(code, 1);
    assert!(err.contains("band 1-5 does not fit 4 trial(s)"), "{err}");
    // Read as 8 trials, every side is short: partial, not a row of failures.
    let (code, out, _) = b.run(&[], &["--from-trials", "t.jsonl"]);
    assert_eq!(code, 4, "{out}");
    assert!(out.contains("2 unmeasured"), "{out}");
    assert_eq!(b.asked().len(), 0, "no API, provider or judge was called");
}

#[test]
fn a_plan_and_a_refused_estimate_call_nothing() {
    let b = Bench::new("plan");
    let (code, out, err) = b.run(&[], &live("spec.yml", &["--plan", "--case", "far"]));
    assert_eq!(code, 0, "{err}");
    assert!(out.contains("1 case(s) x 8 trials x 2 models"), "{out}");
    assert!(err.contains("16 generation + 0 judge call(s)"), "{err}");
    let (code, _, err) = b.run(&[], &live("spec.yml", &["--case", "nope"]));
    assert_eq!(code, 1);
    assert!(err.contains("no case has id 'nope'"), "{err}");

    // Priced models: the pre-flight refuses before the first call, with nothing written.
    let models = "targets:\n  - { label: small, provider: openai, model: gpt-4o-mini }\n  - { label: big, provider: openai, model: gpt-4o }\ncases:\n  - { id: a, input: a, expected: a }\n";
    b.write("models.yml", &format!("{HEAD}{models}"));
    let args = live("models.yml", &["--report", "r.json"]);
    let (code, _, err) = b.run(&["--max-cost", "0.001"], &args);
    assert_eq!(code, 1);
    assert!(err.contains("exceeds --max-cost"), "{err}");
    assert!(!b.dir.join("r.json").exists());
    assert_eq!(b.asked().len(), 0);
}

/// Eight answers at temperature 0 are one answer counted eight times, so the draws are not pinned;
/// the judge still is. A judge of the models' own family is warned about in the report.
#[test]
fn draws_are_sampled_and_a_same_family_judge_is_named() {
    let (base, log) = stub::serve(|r| {
        let judging = r.body["model"] == "gpt-5-judge";
        let content = if judging {
            json!({ "ok": { "score": 1, "reasoning": "fine" } }).to_string()
        } else {
            "an answer".to_string()
        };
        Some(json!({
            "choices": [{ "message": { "content": content }, "finish_reason": "stop" }],
            "usage": { "prompt_tokens": 10, "completion_tokens": 5 },
        }))
    });
    let mut b = Bench::new("sampled");
    (b.base, b.log) = (base, log);
    b.write(
        "s.yml",
        "name: judged\njudge: openai/gpt-5-judge\nrubric:\n  dimensions: [ { key: ok, description: fine, weight: 1 } ]\ntargets:\n  - { label: small, provider: openai, model: gpt-4o-mini }\n  - { label: big, provider: openai, model: gpt-4o }\ncases:\n  - { id: a, input: a }\n",
    );
    let (code, out, err) = b.run(&[], &live("s.yml", &["--report", "r.json"]));
    assert_eq!(code, 0, "{out}\n{err}");
    let asked = b.asked();
    let (judged, drawn): (Vec<_>, Vec<_>) =
        asked.iter().partition(|r| r.body["model"] == "gpt-5-judge");
    assert_eq!((drawn.len(), judged.len()), (16, 16));
    assert!(
        drawn.iter().all(|r| r.body.get("temperature").is_none()),
        "{:?}",
        drawn[0]
    );
    let r = b.json("r.json");
    assert_eq!(r["warnings"].as_array().map(Vec::len), Some(2), "{r}");
    assert!(out.contains("SELF-PREFERENCE"), "{out}");
    assert_eq!(r["source"]["judge"], "openai/gpt-5-judge");
    // Neither the judge nor `gpt-4o` is in the shipped price book: said, not counted as free.
    assert_eq!(r["spent"]["unpriced_calls"], 16 + 8, "{r}");
}

/// A case whose input is a recorded event is fetched as `bench --spec` fetches it. One the server
/// does not hold stays in the report without a verdict, and moves no other case's counts.
#[test]
fn an_event_sourced_case_is_fetched_or_reported_unmeasured() {
    let (base, log) = stub::serve(|r| match r.path.as_str() {
        "/v1/events/here" => Some(json!({ "input": "fetched" })),
        "/target" => {
            Some(json!({ "output": if r.body["input"] == "typed" { "yes" } else { "no" } }))
        }
        "/reference" => Some(json!({ "output": "yes" })),
        _ => None,
    });
    let mut b = Bench::new("sourced");
    (b.base, b.log) = (base, log);
    let sha = lighttrack_core::replay_fold::sha256_hex(b"fetched");
    let case = |id: &str, from: &str| format!("  - {{ id: {id}, {from}, expected: \"yes\" }}\n");
    let event = |e: &str| format!("source: {{ event: {e}, sha256: {sha} }}");
    let cases =
        case("lost", &event("gone")) + &case("kept", &event("here")) + &case("own", "input: typed");
    b.write("s.yml", &b.spec(&cases));
    let (code, out, err) = b.run(&[], &live("s.yml", &["--report", "r.json"]));
    assert_eq!(code, 4, "{out}\n{err}");
    let r = b.json("r.json");
    let got: Vec<(&Value, &Value)> = r["cases"]
        .as_array()
        .expect("cases")
        .iter()
        .map(|c| (&c["case"], &c["verdict"]))
        .collect();
    assert_eq!(
        got,
        [
            (&json!("lost"), &json!("unmeasured")),
            (&json!("kept"), &json!("out_of_reach")),
            (&json!("own"), &json!("too_easy")),
        ]
    );
    assert!(
        out.contains("('lost') was not run: this server has no such event"),
        "{out}"
    );
    // Asked for alone, the case that is whole gives a whole report.
    b.asked();
    let (code, _, _) = b.run(&[], &live("s.yml", &["--case", "3"]));
    assert_eq!(code, 0);
    assert!(
        b.asked().iter().all(|r| r.method == "POST"),
        "no event was fetched"
    );
}
