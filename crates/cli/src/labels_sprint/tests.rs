//! The sprint loop against an in-memory stand-in for the session routes. The routes themselves are
//! held by `crates/api/src/tests_label_sessions.rs`; this holds the loop: which key does what,
//! what is posted, and what is printed.

use std::cell::RefCell;
use std::io::Cursor;

use clap::Parser;
use serde_json::{json, Value};

use super::*;
use crate::cli::{Cmd, LabelsCmd};

/// A session of `n` items that records what it was sent.
struct Fake {
    n: u64,
    answered: RefCell<Vec<u64>>,
    posts: RefCell<Vec<Value>>,
    futile_after: Option<usize>,
    blind: bool,
}

impl Fake {
    fn new(n: u64) -> Self {
        Fake {
            n,
            answered: RefCell::new(Vec::new()),
            posts: RefCell::new(Vec::new()),
            futile_after: None,
            blind: true,
        }
    }

    fn session(&self) -> Value {
        json!({
            "id": "s1", "benchmark_id": "b1", "judge": "anthropic/claude-fable-5-2",
            "labeler": "stored-labeler", "threshold": 0.8, "blind": self.blind, "status": "open",
            "strata": { "judge_fail": 26, "judge_pass": 118 },
            "excluded": { "no_candidate": 0, "already_labelled": 0 },
            "queue": (1..=self.n).map(|i| json!({ "score_id": format!("c{i}") })).collect::<Vec<_>>(),
        })
    }

    fn next(&self, after: u64) -> Value {
        let answered = self.answered.borrow();
        let mut out = json!({ "answered": answered.len(), "total": self.n,
                              "remaining": self.n - answered.len() as u64, "item": null });
        if self.futile_after.is_some_and(|k| answered.len() >= k) {
            out["stop"] = json!("futile");
            out["labels_saved"] = json!(self.n - answered.len() as u64);
            return out;
        }
        let open: Vec<u64> = (1..=self.n).filter(|i| !answered.contains(i)).collect();
        if let Some(pos) = open.iter().find(|p| **p > after).or(open.first()) {
            out["item"] = json!({
                "position": pos, "total": self.n, "subject": format!("score:c{pos}"),
                "case_index": pos, "input": format!("issue {pos}"),
                "candidate": format!("answer {pos}"), "candidate_truncated": false,
                "rubric": { "name": "triage", "criteria": [
                    { "key": "triage_correct", "description": "would a maintainer accept it" } ] },
            });
            if !self.blind {
                out["item"]["judge"] = json!({ "pass": true, "value": 0.9, "reasoning": "fine" });
            }
        }
        out
    }

    fn result(&self) -> Value {
        let (a, n) = (self.answered.borrow().len() as u64, self.n);
        let futile = self.futile_after.is_some();
        let done = a == n;
        let mut r = json!({
            "answered": a, "remaining": n - a, "kappa_bar": 0.6,
            "recorded": (done || futile) && self.blind,
            "trust": { "trust": "untrusted",
                       "reasons": ["kappa_below_bar: kappa 0.593 < bar 0.600"] },
            "next": { "step": if futile { "stop" } else if done { "undecided" } else { "continue" },
                      "labels_to_decide": 4700 },
        });
        if done || futile {
            r["table"] = json!({ "pass_pass": 98.0, "pass_fail": 20.0,
                                 "fail_pass": 2.0, "fail_fail": 24.0 });
            r["kappa"] = json!(0.5934);
            r["interval"] = json!({ "lo": 0.36, "hi": 0.79 });
            if self.blind {
                r["calibration"] = json!({ "id": "cal-1" });
            } else {
                r["not_recorded"] = json!("not_blind");
            }
        } else {
            r["not_recorded"] = json!("unanswered");
        }
        r
    }
}

impl Api for Fake {
    fn send(&self, method: Method, path: &str, body: Option<Value>) -> Result<Value> {
        let (path, query) = path.split_once('?').unwrap_or((path, ""));
        match (method.as_str(), path) {
            ("POST", "/v1/label-sessions") => {
                self.posts.borrow_mut().push(body.expect("body"));
                Ok(self.session())
            }
            ("GET", "/v1/label-sessions/s1") => Ok(json!({ "session": self.session() })),
            ("GET", "/v1/label-sessions/s1/next") => {
                let after = query
                    .split('&')
                    .find_map(|kv| kv.strip_prefix("after="))
                    .map_or(0, |v| v.parse().expect("after"));
                Ok(self.next(after))
            }
            ("POST", "/v1/labels") => {
                let b = body.expect("body");
                let pos: u64 = b["subject"].as_str().unwrap()["score:c".len()..]
                    .parse()
                    .unwrap();
                self.answered.borrow_mut().push(pos);
                self.posts.borrow_mut().push(b.clone());
                Ok(b)
            }
            ("POST", "/v1/label-sessions/s1/finish") => Ok(self.result()),
            other => bail!("unexpected request {other:?}"),
        }
    }
}

fn args(line: &str) -> SprintArgs {
    let argv = std::iter::once("lt").chain(line.split_whitespace());
    match Cli::try_parse_from(argv).expect("parse").cmd {
        Cmd::Labels {
            action: LabelsCmd::Sprint(a),
        } => a,
        _ => panic!("not a sprint"),
    }
}

fn drive(fake: &Fake, line: &str, answers: &str) -> (Option<Value>, String) {
    let mut out = Vec::new();
    let result = sprint(
        fake,
        &args(line),
        &mut Cursor::new(answers.as_bytes().to_vec()),
        &mut out,
    )
    .expect("sprint");
    (result, String::from_utf8(out).expect("utf8"))
}

const NEXT_STEPS: [&str; 4] = ["decided", "undecided: ", "stop: ", "continue: "];

fn next_step_lines(out: &str) -> Vec<&str> {
    out.lines()
        .filter(|l| NEXT_STEPS.iter().any(|p| l.starts_with(p)))
        .collect()
}

/// A piped answer file drives a whole session: every item answered, the table printed, and one
/// next-step line.
#[test]
fn a_piped_answer_file_finishes_the_queue_and_prints_the_table_and_one_next_step() {
    let fake = Fake::new(4);
    let (result, out) = drive(
        &fake,
        "labels sprint --benchmark b1 --labeler ana --project p1 --budget 4",
        "p\nf\nx\nn\nmisses the regression label\nf\nP\n",
    );
    assert!(result.is_some());
    let posts = fake.posts.borrow();
    assert_eq!(
        posts[0],
        json!({ "benchmark_id": "b1", "labeler": "ana", "project_id": "p1", "budget": 4 })
    );
    let labels: Vec<(&str, bool)> = posts[1..]
        .iter()
        .map(|b| (b["subject"].as_str().unwrap(), b["pass"].as_bool().unwrap()))
        .collect();
    assert_eq!(
        labels,
        [
            ("score:c1", true),
            ("score:c2", false),
            ("score:c3", false),
            ("score:c4", true)
        ]
    );
    assert_eq!(posts[3]["note"], "misses the regression label");
    assert!(posts[1].get("note").is_none() && posts[4].get("note").is_none());
    assert!(posts[1..]
        .iter()
        .all(|b| b["session_id"] == "s1" && b["labeler"] == "ana" && b["project_id"] == "p1"));
    assert!(out.contains("(one of p, f, n, s, q)"), "{out}");
    assert!(out.contains("judge pass         98.0        20.0"), "{out}");
    assert!(out.contains("judge fail          2.0        24.0"), "{out}");
    assert!(out.contains("kappa 0.593, 95% interval 0.36 to 0.79 (bar 0.60)"));
    assert!(out.contains("Calibration cal-1 recorded."));
    assert!(out.contains("The gate now reads: untrusted (kappa_below_bar"));
    assert_eq!(
        next_step_lines(&out),
        ["undecided: about 4700 more labels would decide"]
    );
    assert!(out.contains("Blind: the judge's verdict is hidden"));
    assert!(!out.contains("Judge:"), "a blind sprint prints no verdict");
}

/// `s` moves on and the skipped item comes back after the rest; `q` leaves the session open and
/// says how to come back.
#[test]
fn skip_comes_back_later_and_quit_leaves_the_session_open() {
    let fake = Fake::new(3);
    let (result, out) = drive(
        &fake,
        "labels sprint --benchmark b1 --labeler ana",
        "s\np\np\nq\n",
    );
    assert!(result.is_none());
    assert_eq!(*fake.answered.borrow(), [2, 3], "item 1 was skipped");
    let shown: Vec<&str> = out.lines().filter(|l| l.starts_with("--- ")).collect();
    assert_eq!(shown.len(), 4, "1, 2, 3, then 1 again: {shown:?}");
    assert!(shown[3].starts_with("--- 1 of 3"));
    assert!(out.contains("Left open at 2 of 3 answered."));
    assert!(out.contains("Resume with: lt labels sprint --resume s1"));
    assert!(next_step_lines(&out).is_empty());
}

/// Running out of piped answers is a quit, never an answer.
#[test]
fn end_of_input_leaves_the_session_open() {
    let fake = Fake::new(3);
    let (result, out) = drive(&fake, "labels sprint --benchmark b1 --labeler ana", "p\n");
    assert!(result.is_none());
    assert_eq!(fake.answered.borrow().len(), 1);
    assert!(out.contains("Resume with: lt labels sprint --resume s1"));
}

#[test]
fn resume_continues_the_same_queue_with_the_sessions_labeler() {
    let fake = Fake::new(3);
    fake.answered.borrow_mut().push(1);
    let (result, out) = drive(&fake, "labels sprint --resume s1", "f\np\n");
    assert!(result.is_some());
    assert_eq!(*fake.answered.borrow(), [1, 2, 3]);
    let posts = fake.posts.borrow();
    assert!(posts.iter().all(|b| b["labeler"] == "stored-labeler"));
    assert!(
        !out.contains("--- 1 of 3"),
        "an answered item is not asked again"
    );
}

#[test]
fn a_futile_session_stops_and_points_at_the_forge() {
    let mut fake = Fake::new(10);
    fake.futile_after = Some(2);
    let (result, out) = drive(
        &fake,
        "labels sprint --benchmark b1 --labeler ana",
        "f\nf\nf\nf\n",
    );
    assert!(result.is_some());
    assert_eq!(fake.answered.borrow().len(), 2);
    assert!(out.contains("Stopped early"), "{out}");
    assert!(out.contains("8 labels saved."));
    assert_eq!(
        next_step_lines(&out),
        ["stop: this judge will not clear the bar by labelling; run lt judges forge"]
    );
}

#[test]
fn show_judge_opens_a_session_that_is_not_blind_and_says_it_certifies_nothing() {
    let mut fake = Fake::new(1);
    fake.blind = false;
    let (_, out) = drive(
        &fake,
        "labels sprint --benchmark b1 --labeler ana --show-judge",
        "p\n",
    );
    assert_eq!(fake.posts.borrow()[0]["blind"], false);
    assert!(out.contains("Judge: pass (0.9). fine"));
    assert!(out.contains("Nothing recorded: the session was not blind (not_blind)."));
}

#[test]
fn the_keys_are_read_loosely_and_nothing_else_is_an_answer() {
    assert_eq!(key(" P "), Key::Answer(true));
    assert_eq!(key("fail"), Key::Answer(false));
    assert_eq!(key("s"), Key::Skip);
    assert_eq!(key(""), Key::Unknown);
    assert_eq!(key("yes"), Key::Unknown);
}
