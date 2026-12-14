//! `lt judges forge` against an in-memory stand-in for the split routes. The routes themselves
//! are held by `crates/api/src/tests_judge_forge.rs`; this holds the verb: which flags make which
//! requests, and what a person is told.

use std::cell::RefCell;

use clap::Parser;
use serde_json::{json, Value};

use super::*;
use crate::cli::{Cmd, JudgesCmd};

#[derive(Default)]
struct Fake {
    calls: RefCell<Vec<(String, String, Option<Value>)>>,
    unsealed: bool,
    verdict: &'static str,
}

fn half(line: f64, kappa: f64) -> Value {
    json!({ "threshold": line, "n": 72, "kappa": kappa, "kappa_lo": kappa - 0.2,
            "kappa_hi": kappa + 0.2 })
}

impl Fake {
    fn result(&self) -> Value {
        json!({ "trial_id": "t-90", "kind": "threshold", "candidate": { "threshold": 0.9 },
                "stock": half(0.8, 0.55), "tuned": half(0.9, 0.70), "difference": 0.15,
                "verdict": self.verdict, "prior_unseals": 1 })
    }

    fn split(&self) -> Value {
        let mut s = json!({ "id": "sp1", "rubric_id": "r1", "judge": "anthropic/j",
            "benchmark_id": "b1", "train_n": 72, "sealed_n": 72, "train_cases": 18,
            "sealed_cases": 18, "train_stock": half(0.8, 0.60) });
        if self.unsealed {
            s["unsealed_at"] = json!("2026-12-14T00:00:00Z");
            s["sealed_result"] = self.result();
        }
        s
    }
}

impl Api for Fake {
    fn send(&self, method: Method, path: &str, body: Option<Value>) -> Result<Value> {
        self.calls
            .borrow_mut()
            .push((method.to_string(), path.to_string(), body));
        let path = path.split('?').next().unwrap_or(path);
        Ok(match (method.as_str(), path) {
            ("POST", "/v1/label-splits") => json!({ "split": self.split(),
                "excluded": { "no_case": 3, "other_benchmark": 0 } }),
            ("GET", "/v1/label-splits/sp1") => json!({ "split": self.split(), "trials": [
                { "id": "t-90", "half": "train", "kappa": 0.7,
                  "candidate": { "threshold": 0.9 } } ] }),
            ("POST", "/v1/judge-trials") => json!({ "split_id": "sp1", "stock": half(0.8, 0.60),
                "unsealed": self.unsealed,
                "trials": [
                    { "id": "t-90", "kappa": 0.70, "kappa_lo": 0.5, "kappa_hi": 0.9,
                      "candidate": { "threshold": 0.9 } },
                    { "id": "t-50", "kappa": 0.50, "candidate": { "threshold": 0.5 } } ],
                "skipped": [{ "threshold": 0.95, "reason": "kappa_undefined" }] }),
            ("POST", "/v1/label-splits/sp1/unseal") => {
                json!({ "split_id": "sp1", "result": self.result() })
            }
            ("POST", "/v1/label-splits/sp1/accept") => json!({ "split_id": "sp1",
                "rubric": { "id": "r2", "version": 2 }, "supersedes": "r1",
                "threshold": { "from": 0.8, "to": 0.9 }, "trust": "unknown" }),
            other => bail!("unexpected request {other:?}"),
        })
    }
}

fn args(line: &[&str]) -> ForgeArgs {
    let mut argv = vec!["lt", "judges", "forge"];
    argv.extend_from_slice(line);
    match Cli::try_parse_from(argv).expect("parses").cmd {
        Cmd::Judges {
            action: JudgesCmd::Forge(a),
        } => a,
        _ => panic!("not `judges forge`"),
    }
}

fn run_with(fake: &Fake, line: &[&str]) -> (Result<Value>, String) {
    let mut out = Vec::new();
    let got = forge(fake, &args(line), &mut out);
    (got, String::from_utf8(out).expect("utf8"))
}

#[test]
fn a_new_forge_splits_then_tries_thresholds_on_the_train_half() {
    let fake = Fake::default();
    let (got, text) = run_with(
        &fake,
        &[
            "--rubric",
            "r1",
            "--judge",
            "j",
            "--project",
            "p1",
            "--thresholds",
            "0.5,0.9",
        ],
    );
    got.expect("ok");
    let calls = fake.calls.borrow();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0].1, "/v1/label-splits");
    assert_eq!(
        calls[0].2,
        Some(json!({ "rubric_id": "r1", "judge": "j", "project_id": "p1" }))
    );
    assert_eq!(calls[1].1, "/v1/judge-trials");
    assert_eq!(
        calls[1].2,
        Some(json!({ "split_id": "sp1", "project_id": "p1", "thresholds": [0.5, 0.9] }))
    );
    assert!(text.contains("train  72 pairs on 18 cases"), "{text}");
    assert!(
        text.contains("sealed 72 pairs on 18 cases (closed)"),
        "{text}"
    );
    assert!(text.contains("left out: 3 labelled verdicts"), "{text}");
    assert!(
        text.contains("kappa 0.600 (95% 0.40 to 0.80)"),
        "the stock judge: {text}"
    );
    assert!(text.contains("+0.100") && text.contains("t-90"), "{text}");
    assert!(text.contains("-0.100") && text.contains("t-50"), "{text}");
    assert!(
        text.contains("0.95") && text.contains("not tried"),
        "{text}"
    );
    assert!(
        text.contains("--split sp1 --unseal --trial <trial>"),
        "{text}"
    );
    assert!(text.contains("read once"), "{text}");
    assert!(
        !text.contains("0.550"),
        "nothing of the sealed half: {text}"
    );
}

#[test]
fn default_thresholds_are_the_servers_to_choose() {
    let fake = Fake::default();
    run_with(&fake, &["--rubric", "r1", "--judge", "j"])
        .0
        .expect("ok");
    let calls = fake.calls.borrow();
    assert_eq!(calls[1].2, Some(json!({ "split_id": "sp1" })));
}

#[test]
fn unseal_prints_both_readings_and_the_verdict() {
    let fake = Fake {
        verdict: "better",
        ..Fake::default()
    };
    let (got, text) = run_with(&fake, &["--split", "sp1", "--unseal", "--trial", "t-90"]);
    got.expect("ok");
    let calls = fake.calls.borrow();
    assert_eq!(calls[1].1, "/v1/label-splits/sp1/unseal");
    assert_eq!(calls[1].2, Some(json!({ "trial_id": "t-90" })));
    assert!(
        text.contains("as it is  pass line 0.80: kappa 0.550"),
        "{text}"
    );
    assert!(
        text.contains("candidate pass line 0.90: kappa 0.700"),
        "{text}"
    );
    assert!(text.contains("difference +0.150"), "{text}");
    assert!(text.contains("read 1 time(s) before"), "{text}");
    assert!(text.contains("verdict: better"), "{text}");
    assert!(text.contains("--split sp1 --accept"), "{text}");
}

#[test]
fn a_result_that_is_not_better_offers_no_accept() {
    let fake = Fake {
        verdict: "not_better",
        ..Fake::default()
    };
    let (_, text) = run_with(&fake, &["--split", "sp1", "--unseal", "--trial", "t-90"]);
    assert!(text.contains("verdict: not_better"), "{text}");
    assert!(!text.contains("--accept"), "{text}");
}

/// A spent split shows what it found and fails, without asking the server to unseal again.
#[test]
fn a_second_unseal_shows_the_stored_result_and_fails() {
    let fake = Fake {
        unsealed: true,
        verdict: "not_better",
        ..Fake::default()
    };
    let (got, text) = run_with(&fake, &["--split", "sp1", "--unseal", "--trial", "t-50"]);
    assert!(got.is_err());
    assert!(text.contains("verdict: not_better"), "{text}");
    let calls = fake.calls.borrow();
    assert!(calls.iter().all(|c| !c.1.ends_with("/unseal")), "{calls:?}");
}

#[test]
fn accept_says_what_was_minted_and_that_nothing_was_certified() {
    let fake = Fake {
        unsealed: true,
        verdict: "better",
        ..Fake::default()
    };
    let (got, text) = run_with(&fake, &["--split", "sp1", "--accept"]);
    got.expect("ok");
    assert_eq!(fake.calls.borrow()[0].1, "/v1/label-splits/sp1/accept");
    assert!(
        text.contains("rubric r2 (version 2) supersedes r1: pass line 0.80 -> 0.90"),
        "{text}"
    );
    assert!(text.contains("trust: unknown"), "{text}");
    assert!(text.contains("threshold: 0.90"), "the spec edit: {text}");
    assert!(text.contains("lt labels sprint --benchmark b1"), "{text}");
}

#[test]
fn a_bare_split_shows_its_record() {
    let fake = Fake {
        unsealed: true,
        verdict: "better",
        ..Fake::default()
    };
    let (got, text) = run_with(&fake, &["--split", "sp1"]);
    got.expect("ok");
    assert_eq!(fake.calls.borrow().len(), 1);
    assert!(
        text.contains("sealed 72 pairs on 18 cases (read)"),
        "{text}"
    );
    assert!(text.contains("1 trial(s) on record"), "{text}");
    assert!(text.contains("verdict: better"), "{text}");
}

#[test]
fn flags_that_cannot_mean_anything_together_are_refused() {
    let parse = |line: &[&str]| {
        let mut argv = vec!["lt", "judges", "forge"];
        argv.extend_from_slice(line);
        Cli::try_parse_from(argv).is_ok()
    };
    assert!(!parse(&[]), "needs a rubric and judge, or a split");
    assert!(!parse(&["--rubric", "r1"]), "a rubric without a judge");
    assert!(
        !parse(&["--split", "s", "--unseal"]),
        "unseal without a trial"
    );
    assert!(
        !parse(&["--split", "s", "--trial", "t"]),
        "a trial without unseal"
    );
    assert!(!parse(&[
        "--split", "s", "--accept", "--unseal", "--trial", "t"
    ]));
    assert!(!parse(&["--split", "s", "--rubric", "r1", "--judge", "j"]));
    assert!(!parse(&["--accept"]), "accept without a split");
    assert!(parse(&["--split", "s", "--thresholds", "0.6,0.7"]));
}
