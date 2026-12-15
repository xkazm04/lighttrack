//! `hide_expected`, read off the wire: every public way to judge a case under a rubric is driven at
//! a loopback stub of the OpenAI API, and what the stub received is searched for the expected
//! answer. The `exact` dimension in the same rubric is the other half of the claim: it still reads
//! the value the judge never saw.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};

use lighttrack_core::test_env::EnvGuard;
use lighttrack_core::Rubric;
use lighttrack_engine::{
    run_rubric_batch, run_rubric_judge, run_rubric_judge_with_evidence, BatchCase, EngineConfig,
    RubricOutcome,
};

/// Appears in no rubric text, input or instruction, so one hit on the wire is a leak.
const SECRET: &str = "zebra-41";

type Bodies = Arc<Mutex<Vec<String>>>;

/// The judge's answer to whichever prompt arrived: the single verdict, the batched one, or either
/// half of the grounding procedure.
fn verdict(prompt: &str) -> Value {
    if prompt.contains("INDEPENDENT cases") {
        let v = |id: &str| json!({ "case_id": id, "style": { "score": 1.0, "reasoning": "r" } });
        json!({ "verdicts": [v("case-0"), v("case-1")] })
    } else if prompt.contains("list of standalone claims") {
        json!({ "claims": ["a claim"] })
    } else if prompt.contains("EVIDENCE PASSAGES entail") {
        json!({ "verdicts": [{ "claim": 1, "supported": true, "reason": "r" }] })
    } else {
        json!({ "style": { "score": 1.0, "reasoning": "r" } })
    }
}

/// A loopback chat-completions endpoint that records every request body.
fn stub() -> (String, Bodies) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let base = format!("http://{}", listener.local_addr().unwrap());
    let bodies: Bodies = Arc::default();
    let log = Arc::clone(&bodies);
    // Daemon: the test process exiting takes it with it.
    std::thread::spawn(move || {
        for conn in listener.incoming() {
            let Ok(mut sock) = conn else { continue };
            let mut reader = BufReader::new(sock.try_clone().expect("clone socket"));
            let mut len = 0u64;
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                    break;
                }
                if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    len = v.trim().parse().unwrap_or(0);
                }
            }
            let mut body = String::new();
            let _ = reader.take(len).read_to_string(&mut body);
            let answer = json!({
                "model": "stub",
                "choices": [{ "finish_reason": "stop",
                              "message": { "content": verdict(&body).to_string() } }],
                "usage": { "prompt_tokens": 1, "completion_tokens": 1 }
            })
            .to_string();
            log.lock().unwrap().push(body);
            let _ = write!(
                sock,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\
                 Connection: close\r\n\r\n{answer}",
                answer.len()
            );
        }
    });
    (base, bodies)
}

fn rubric(hide: bool, grounded: bool) -> Rubric {
    let mut dims = vec![
        json!({ "key": "style", "description": "reads well", "weight": 1.0 }),
        json!({ "key": "answer", "description": "the right one", "weight": 1.0, "kind": "exact" }),
    ];
    if grounded {
        dims.push(
            json!({ "key": "support", "description": "s", "weight": 1.0, "kind": "grounding" }),
        );
    }
    serde_json::from_value(json!({ "name": "t", "dimensions": dims, "hide_expected": hide }))
        .expect("rubric literal")
}

fn exact(o: &RubricOutcome) -> f64 {
    let d = o.dimensions.iter().find(|d| d.key == "answer");
    d.expect("the exact dimension is scored").score
}

/// Judge `output` through every entry point, with [`SECRET`] as the expected answer.
fn judge_everywhere(cfg: &EngineConfig, hide: bool, output: &str) -> Vec<RubricOutcome> {
    let (plain, grounded) = (rubric(hide, false), rubric(hide, true));
    let want = Some(SECRET);
    let mut out = vec![
        run_rubric_judge(cfg, "openai", "stub", &plain, "q", want, output, 1, 1).expect("single"),
        run_rubric_judge_with_evidence(
            cfg,
            "openai",
            "stub",
            &grounded,
            "q",
            want,
            output,
            &["a passage".to_string()],
            1,
            1,
        )
        .expect("with evidence"),
    ];
    let case = || BatchCase {
        input: "q",
        expected: want,
        output,
    };
    let batch = run_rubric_batch(cfg, "openai", "stub", &plain, &[case(), case()], 1, 1);
    out.extend(batch.expect("batch").into_iter().map(|o| o.expect("case")));
    out
}

#[test]
fn no_judge_path_sends_a_hidden_expected_answer_and_exact_still_reads_it() {
    let mut env = EnvGuard::lock();
    let (base, bodies) = stub();
    env.set("OPENAI_API_KEY", "test-key-not-a-secret")
        .set("LIGHTTRACK_OPENAI_BASE", &base);
    let cfg = EngineConfig::default();

    let wrong = judge_everywhere(&cfg, true, "lion");
    let sent = std::mem::take(&mut *bodies.lock().unwrap());
    assert_eq!(sent.len(), 5, "single, rubric + cut + check, one batch");
    for body in &sent {
        assert!(!body.contains(SECRET), "leaked: {body}");
        assert!(!body.contains("REFERENCE / EXPECTED") && !body.contains("and the reference"));
    }
    assert!(
        wrong.iter().all(|o| exact(o) == 0.0),
        "exact read it: wrong"
    );
    let right = judge_everywhere(&cfg, true, SECRET);
    assert!(
        right.iter().all(|o| exact(o) == 1.0),
        "exact read it: right"
    );

    // The control: without the setting the same three rubric prompts do carry it, so the search
    // above could have found it.
    bodies.lock().unwrap().clear();
    judge_everywhere(&cfg, false, "lion");
    let sent = bodies.lock().unwrap();
    assert_eq!(sent.iter().filter(|b| b.contains(SECRET)).count(), 3);
}
