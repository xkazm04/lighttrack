use std::sync::Mutex;
use std::time::Duration;

use lighttrack_engine::{
    ChatOutcome, ChatRequest, Determinism, EngineError, GenOutcome, SchemaEnforcement,
};

use super::*;

/// A scripted generator: each provider answers with the next result in its queue. A scripted
/// answer starting with `TOOL:` is returned as a tool call named by the rest of the line.
pub(crate) struct Script {
    pub calls: Mutex<Vec<String>>,
    pub script: Mutex<Vec<(String, Result<String, EngineError>)>>,
    /// Every request seen, so a test can assert what reached the "provider".
    pub seen: Mutex<Vec<ChatRequest>>,
}

impl Script {
    pub(crate) fn new(script: Vec<(&str, Result<&str, EngineError>)>) -> Script {
        Script {
            calls: Mutex::new(Vec::new()),
            seen: Mutex::new(Vec::new()),
            script: Mutex::new(
                script
                    .into_iter()
                    .map(|(p, r)| (p.to_string(), r.map(str::to_string)))
                    .collect(),
            ),
        }
    }
}

pub(crate) fn outcome(text: &str, model: &str) -> GenOutcome {
    GenOutcome {
        attempts: 1,
        output: text.to_string(),
        cost_usd: Some(0.01),
        model: model.to_string(),
        latency_ms: Some(5),
        input_tokens: Some(10),
        output_tokens: Some(3),
        reasoning_tokens: None,
        determinism: Determinism::BestEffort,
        schema: SchemaEnforcement::NotRequested,
    }
}

impl Generator for Script {
    fn generate(
        &self,
        target: &Target,
        req: &ChatRequest,
    ) -> lighttrack_engine::Result<ChatOutcome> {
        self.calls.lock().unwrap().push(target.spec());
        self.seen.lock().unwrap().push(req.clone());
        let mut script = self.script.lock().unwrap();
        let pos = script
            .iter()
            .position(|(p, _)| *p == target.provider)
            .unwrap_or_else(|| panic!("no scripted answer for {}", target.provider));
        let (_, r) = script.remove(pos);
        r.map(|t| match t.strip_prefix("TOOL:") {
            Some(name) => ChatOutcome {
                gen: outcome("", &target.model),
                tool_calls: Some(serde_json::json!([{ "id": "call_1", "type": "function",
                    "function": { "name": name, "arguments": "{}" } }])),
                finish_reason: Some("tool_calls".into()),
            },
            None => ChatOutcome::text(outcome(&t, &target.model)),
        })
    }
}

fn chain() -> Vec<Target> {
    vec![
        Target::parse("anthropic/claude-sonnet-5").unwrap(),
        Target::parse("codex/gpt-5.5").unwrap(),
    ]
}

fn prompt() -> ChatRequest {
    ChatRequest::single(None, "hi", None)
}

fn limit() -> EngineError {
    EngineError::RateLimited {
        who: "claude".into(),
        retry_after: None,
    }
}

#[test]
fn classification_reads_the_seat_out_of_a_cli_stderr() {
    let hold = Duration::from_secs(300);
    let nz = |s: &str| EngineError::NonZero {
        code: 1,
        stderr: s.into(),
    };
    assert_eq!(
        classify(&nz("Claude usage limit reached. Resets at 3pm"), hold),
        Verdict::Exhausted(hold)
    );
    assert_eq!(
        classify(&nz("Not logged in · Please run /login"), hold),
        Verdict::Exhausted(hold)
    );
    assert_eq!(classify(&nz("segfault"), hold), Verdict::Transient);
    assert_eq!(
        classify(
            &EngineError::RateLimited {
                who: "x".into(),
                retry_after: Some(Duration::from_secs(42))
            },
            hold
        ),
        Verdict::Exhausted(Duration::from_secs(42))
    );
    assert_eq!(
        classify(
            &EngineError::BadRequest {
                who: "x".into(),
                status: 400,
                body: String::new()
            },
            hold
        ),
        Verdict::Terminal
    );
}

#[test]
fn a_usage_limit_falls_over_and_holds_the_seat_for_the_next_call() {
    let gen = Script::new(vec![
        ("anthropic", Err(limit())),
        ("codex", Ok("from codex")),
        ("codex", Ok("again")),
    ]);
    let cooldowns = Cooldowns::default();
    let run = ChainRun {
        gen: &gen,
        cooldowns: &cooldowns,
        default_hold: Duration::from_secs(300),
        simulate_exhausted: None,
    };
    let r = run.run(&chain(), &prompt());
    assert!(r.fell_back());
    assert_eq!(r.outcome().unwrap().1.gen.output, "from codex");
    assert_eq!(r.attempts.len(), 2);

    // Second call: the primary is not even tried.
    let r = run.run(&chain(), &prompt());
    assert!(matches!(
        r.attempts[0].kind,
        AttemptKind::SkippedCooling { .. }
    ));
    assert_eq!(r.outcome().unwrap().1.gen.output, "again");
    assert_eq!(gen.calls.lock().unwrap().len(), 3);
}

#[test]
fn a_terminal_failure_stops_the_chain_without_spending_the_second_seat() {
    let gen = Script::new(vec![(
        "anthropic",
        Err(EngineError::BadRequest {
            who: "claude".into(),
            status: 400,
            body: "bad schema".into(),
        }),
    )]);
    let cooldowns = Cooldowns::default();
    let run = ChainRun {
        gen: &gen,
        cooldowns: &cooldowns,
        default_hold: Duration::from_secs(300),
        simulate_exhausted: None,
    };
    let r = run.run(&chain(), &prompt());
    assert!(r.served.is_none());
    assert_eq!(r.attempts.len(), 1);
    assert_eq!(gen.calls.lock().unwrap().len(), 1);
    assert_eq!(cooldowns.snapshot().len(), 0);
}

#[test]
fn a_success_clears_an_earlier_hold_and_a_simulated_limit_never_calls_the_seat() {
    let gen = Script::new(vec![("codex", Ok("ok")), ("anthropic", Ok("back"))]);
    let cooldowns = Cooldowns::default();
    let run = ChainRun {
        gen: &gen,
        cooldowns: &cooldowns,
        default_hold: Duration::from_secs(300),
        simulate_exhausted: Some("anthropic"),
    };
    let r = run.run(&chain(), &prompt());
    assert!(r.fell_back());
    // Only codex was actually called: the simulation short-circuits the seat, and the drill is
    // scoped to its own request: no hold is left behind for live traffic.
    assert_eq!(gen.calls.lock().unwrap().as_slice(), ["codex/gpt-5.5"]);
    assert_eq!(cooldowns.snapshot().len(), 0);

    let run = ChainRun {
        simulate_exhausted: None,
        ..run
    };
    let r = run.run(&chain(), &prompt());
    assert!(!r.fell_back());
    let rep = report(&r);
    assert_eq!(rep[0]["outcome"], "served");
}

/// A hold is on the seat, not the provider string: exhausting `codex` also holds `openai/...`
/// (same OpenAI seat), and leaves a different lab's seat alone.
#[test]
fn a_hold_covers_every_provider_on_the_same_seat() {
    let gen = Script::new(vec![
        ("codex", Err(limit())),
        ("anthropic", Ok("from claude")),
        ("anthropic", Ok("from claude again")),
    ]);
    let cooldowns = Cooldowns::default();
    let run = ChainRun {
        gen: &gen,
        cooldowns: &cooldowns,
        default_hold: Duration::from_secs(300),
        simulate_exhausted: None,
    };
    let codex_first = vec![
        Target::parse("codex/gpt-5.5").unwrap(),
        Target::parse("anthropic/claude-sonnet-5").unwrap(),
    ];
    assert!(run.run(&codex_first, &prompt()).fell_back());

    let openai_first = vec![
        Target::parse("openai/gpt-5.5").unwrap(),
        Target::parse("anthropic/claude-sonnet-5").unwrap(),
    ];
    let r = run.run(&openai_first, &prompt());
    assert!(matches!(
        r.attempts[0].kind,
        AttemptKind::SkippedCooling { .. }
    ));
    assert_eq!(r.served, Some(1));
    // openai/ was never called: the hold earned on codex covered it.
    assert_eq!(
        gen.calls.lock().unwrap().as_slice(),
        [
            "codex/gpt-5.5",
            "anthropic/claude-sonnet-5",
            "anthropic/claude-sonnet-5"
        ]
    );
}

fn refused(kind: lighttrack_engine::Refusal) -> EngineError {
    EngineError::Refused {
        kind,
        detail: "this target cannot run here".into(),
    }
}

/// A refused configuration (effort the adapter cannot express, no key, no adapter) is a fact about
/// that target: the chain moves on and the seat is NOT put on hold, because it is unconfigured, not
/// spent.
#[test]
fn a_refused_configuration_fails_over_without_holding_the_seat() {
    use lighttrack_engine::Refusal;
    for kind in [
        Refusal::EffortUnsupported,
        Refusal::MissingCredential,
        Refusal::NoAdapter,
    ] {
        let gen = Script::new(vec![
            ("anthropic", Err(refused(kind))),
            ("codex", Ok("from codex")),
        ]);
        let cooldowns = Cooldowns::default();
        let run = ChainRun {
            gen: &gen,
            cooldowns: &cooldowns,
            default_hold: Duration::from_secs(300),
            simulate_exhausted: None,
        };
        let r = run.run(&chain(), &prompt());
        assert_eq!(r.served, Some(1), "{kind:?} must fail over");
        assert_eq!(
            cooldowns.snapshot().len(),
            0,
            "{kind:?} must not hold the seat"
        );
        assert!(matches!(
            &r.attempts[0].kind,
            AttemptKind::Failed {
                verdict: Verdict::Refused,
                ..
            }
        ));
    }
}

/// The counterpart: a tool-contract refusal (tool history sent to a single-prompt provider, which
/// the engine raises as a plain `Other`) must keep STOPPING the chain. The pre-dispatch guard only
/// checks `tools`, so this verdict is what stops a tool conversation silently continuing on a
/// seat that would answer it as prose.
#[test]
fn a_tool_contract_refusal_does_not_advance_the_chain() {
    let gen = Script::new(vec![(
        "anthropic",
        Err(EngineError::Other(
            "this provider takes a single prompt and cannot run tools; send tool-using              conversations to an OpenAI-shaped provider"
                .into(),
        )),
    )]);
    let cooldowns = Cooldowns::default();
    let run = ChainRun {
        gen: &gen,
        cooldowns: &cooldowns,
        default_hold: Duration::from_secs(300),
        simulate_exhausted: None,
    };
    let r = run.run(&chain(), &prompt());
    assert!(r.served.is_none());
    assert_eq!(r.attempts.len(), 1, "the second seat must not be tried");
    assert_eq!(gen.calls.lock().unwrap().len(), 1);
    assert!(matches!(
        &r.attempts[0].kind,
        AttemptKind::Failed {
            verdict: Verdict::Terminal,
            ..
        }
    ));
}

#[test]
fn a_codex_usage_limit_exhausts_the_seat_through_the_shared_classifier() {
    let hold = Duration::from_secs(300);
    let e = EngineError::SeatExhausted {
        who: "codex".into(),
        detail: "You've hit your usage limit.".into(),
    };
    assert_eq!(classify(&e, hold), Verdict::Exhausted(hold));
}
