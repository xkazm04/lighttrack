//! `run_compare` end to end, offline: one loopback HTTP stub plays the LightTrack API *and* two
//! HTTP-kind targets, so the annotator call sites inside the run are reached by the real code path
//! instead of every test calling `annotate_*` directly.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};

use clap::Parser;
use serde_json::{json, Value};

use lighttrack_core::{Benchmark, BenchmarkCase};
use lighttrack_engine::EngineConfig;

use super::params::CompareParams;
use super::run::{compare_matrix, Outcome};
use crate::cli::Cli;
use crate::runctl::RunControl;
use crate::targets::ResolvedTarget;

type Posts = Arc<Mutex<Vec<(String, Value)>>>;

fn read_request(s: &mut TcpStream) -> Option<(String, String, Vec<u8>)> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    let head_end = loop {
        let n = s.read(&mut chunk).ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&chunk[..n]);
        if let Some(p) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break p + 4;
        }
    };
    let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
    let len = head
        .lines()
        .find_map(|l| {
            let (k, v) = l.split_once(':')?;
            k.eq_ignore_ascii_case("content-length")
                .then(|| v.trim().parse::<usize>().ok())?
        })
        .unwrap_or(0);
    while buf.len() < head_end + len {
        let n = s.read(&mut chunk).ok()?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
    }
    let mut first = head.lines().next()?.split_whitespace();
    let (method, path) = (first.next()?.to_string(), first.next()?.to_string());
    Some((method, path, buf[head_end..].to_vec()))
}

fn answer(method: &str, path: &str, body: &[u8], posts: &Posts) -> Value {
    let body: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
    match (method, path) {
        ("GET", "/v1/rubrics/rub") => json!({
            "id": "rub", "project_id": "p", "name": "hit",
            "dimensions": [{ "key": "hit", "description": "contains the reference", "kind": "contains" }],
        }),
        ("GET", "/v1/prices") => json!([]),
        ("GET", _) => json!([]),
        // `strong` answers every case; `weak` only the easy ones — so the tiers separate them.
        ("POST", "/t/strong") | ("POST", "/t/weak") => {
            let input = body["input"].as_str().unwrap_or("");
            let expected = body["expected"].as_str().unwrap_or("");
            let right = path == "/t/strong" || input.contains("easy");
            let cost = if path == "/t/strong" { 0.004 } else { 0.001 };
            json!({
                "output": if right { expected } else { "nope" },
                "cost_usd": cost, "latency_ms": if path == "/t/strong" { 200 } else { 50 },
            })
        }
        ("POST", p) => {
            posts.lock().unwrap().push((p.to_string(), body));
            json!({})
        }
        _ => Value::Null,
    }
}

fn serve(posts: Posts) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let base = format!("http://{}", listener.local_addr().expect("addr"));
    std::thread::spawn(move || {
        for conn in listener.incoming().flatten() {
            let posts = posts.clone();
            std::thread::spawn(move || {
                let mut conn = conn;
                let Some((m, p, body)) = read_request(&mut conn) else {
                    return;
                };
                let out = answer(&m, &p, &body, &posts).to_string();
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

#[test]
fn run_compare_reaches_the_tier_frontier_and_discrimination_annotators() {
    let posts: Posts = Arc::default();
    let base = serve(posts.clone());
    let cli = Cli::parse_from(["lt-runner", "--base", &base, "serve"]);
    let http = crate::http::client().expect("client");
    let bench: Benchmark = serde_json::from_value(json!({
        "id": "bid", "project_id": "p", "name": "offline", "rubric": "r",
        "judge_model": "haiku", "rubric_id": "rub",
    }))
    .expect("benchmark");
    let cases: Vec<BenchmarkCase> = ["easy a", "easy b", "easy c", "hard a", "hard b", "hard c"]
        .iter()
        .map(|i| {
            serde_json::from_value(json!({
                "input": i, "expected": "ok", "difficulty": i.split(' ').next().unwrap(),
            }))
            .expect("case")
        })
        .collect();
    let targets: Vec<ResolvedTarget> = ["strong", "weak"]
        .iter()
        .map(|n| {
            ResolvedTarget::literal(
                serde_json::from_value(json!({
                    "provider": "http", "model": n,
                    "kind": { "type": "http", "url": format!("{base}/t/{n}") },
                }))
                .expect("target"),
            )
        })
        .collect();
    let ctl = RunControl::inert();
    let engine = EngineConfig::default();
    let outcome = compare_matrix(&CompareParams {
        cli: &cli,
        http: &http,
        engine: &engine,
        bench: &bench,
        cases: &cases,
        targets: &targets,
        samples: 1,
        gen_samples: 1,
        pairwise: false,
        jobs: 2,
        report_extra: None,
        ctl: &ctl,
    })
    .expect("compare run");
    let Outcome::Done(done) = outcome else {
        panic!("the run was refused before spending");
    };

    // Cross-target annotators, on the summary the operator is shown.
    let s = &done.summary;
    assert_eq!(s["targets"].as_array().map(Vec::len), Some(2), "{s}");
    assert!(
        s["frontier"]["non_dominated"].as_array().is_some(),
        "the frontier annotation is missing: {s}"
    );
    assert!(s["recommendation"].is_object(), "{s}");
    let tiers = s["tier_discrimination"]["tiers"]
        .as_array()
        .expect("tier_discrimination");
    assert!(tiers.len() >= 2, "easy and hard both reported: {s}");

    // Per-target annotator, on the run reports that were POSTed.
    let posted = posts.lock().unwrap();
    let runs: Vec<&Value> = posted
        .iter()
        .filter(|(p, _)| p == "/v1/benchmark-runs")
        .map(|(_, b)| &b["report"])
        .collect();
    assert_eq!(runs.len(), 2, "one run per target");
    for r in &runs {
        assert!(r["tiers"].as_array().is_some_and(|t| t.len() == 2), "{r}");
    }
    let weak = runs
        .iter()
        .find(|r| r["target"] == "http/weak")
        .expect("weak run");
    let hard = weak["tiers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["tier"] == "hard")
        .unwrap();
    assert_eq!(hard["mean"], json!(0.0), "weak fails the hard tier: {weak}");
    assert_eq!(
        posted.iter().filter(|(p, _)| p == "/v1/scores").count(),
        12,
        "every judged cell posts its verdict"
    );
}
