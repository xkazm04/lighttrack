//! Tests for [`super`]: the pre-flight estimate and the live ceiling.

use super::*;
use serde_json::json;

/// Every API billed: a key routes Anthropic to the Messages API, as in a paid deployment.
const KEYED: Routing = Routing {
    anthropic_api_key: true,
};
/// No key: `claude -p` answers Anthropic models on the seat.
const SEATED: Routing = Routing {
    anthropic_api_key: false,
};

fn price(provider: &str, model: &str, i: f64, o: f64) -> ModelPriceRow {
    serde_json::from_value(json!({
        "provider": provider, "model": model, "input_per_mtok": i, "output_per_mtok": o,
    }))
    .unwrap()
}

fn target(provider: &str, model: &str) -> BenchTarget {
    serde_json::from_value(json!({ "provider": provider, "model": model })).unwrap()
}

/// A target that spells its effort into the model string is still priced from the book.
///
/// This holds today without the estimator doing anything: `model_id::canonicalize` splits a
/// trailing `@lane` off before `PriceBook::candidates` looks the family up, so `opus@xhigh`
/// finds the `opus` row. It is pinned here because nothing else states it, the effort axis made
/// the suffixed spelling common, and the failure mode is the expensive kind — an unpriced target
/// reports 0 rather than an error, and free wins every cost comparison it appears in.
#[test]
fn an_effort_suffixed_model_is_still_priced_from_the_book() {
    let prices = vec![price("anthropic", "opus", 1.0, 1.0)];
    let plain = estimate_compare(
        KEYED,
        &prices,
        &[target("anthropic", "opus")],
        1,
        (1, 1),
        ("o", "j"),
        true,
    );
    let suffixed = estimate_compare(
        KEYED,
        &prices,
        &[target("anthropic", "opus@xhigh")],
        1,
        (1, 1),
        ("o", "j"),
        true,
    );
    assert!(
        plain.usd > 0.0,
        "the fixture prices the bare model, or this test proves nothing"
    );
    assert_eq!(
        suffixed.usd, plain.usd,
        "the effort suffix changes how hard the model thinks, not what a token costs"
    );
    assert!(
        !suffixed.unpriced.iter().any(|u| u.contains("opus")),
        "a priced model must not be reported unpriced: {:?}",
        suffixed.unpriced
    );
}

#[test]
fn estimate_counts_every_paid_call_in_the_matrix() {
    let e = estimate_compare(
        KEYED,
        &[],
        &[target("a", "m"), target("b", "m")],
        200,
        (10, 2),
        ("o", "j"),
        true,
    );
    // 2 targets × 200 cases × 10 candidates = 4000 generations…
    assert_eq!(e.gen_calls, 4000);
    // …each judged twice = 8000 judge calls. This is the fat-finger case the gate exists for.
    assert_eq!(e.judge_calls, 8000);
}

/// **Found by the first live Codex run.** A rubric scored entirely by mechanical checks never
/// calls the judge, and its pre-flight printed "810 judge call(s)" anyway — and listed the unused
/// judge as an unpriced model, a warning about spend that could not happen.
#[test]
fn a_rubric_no_model_judges_estimates_no_judge_calls_and_no_judge_warning() {
    let prices = vec![price("openai", "m", 1_000.0, 1_000.0)];
    let e = estimate_compare(
        KEYED,
        &prices,
        &[target("openai", "m")],
        30,
        (3, 1),
        ("anthropic", "opus@xhigh"),
        false,
    );
    assert_eq!(e.gen_calls, 90);
    assert_eq!(e.judge_calls, 0);
    assert!(
        e.unpriced.is_empty(),
        "an uncalled judge is not an unpriced model: {:?}",
        e.unpriced
    );
    assert!(
        (e.usd - 90.0 * 1.5).abs() < 1e-9,
        "generation only: {}",
        e.usd
    );
    assert!(e.line().contains("0 judge call(s)"), "{}", e.line());
}

#[test]
fn estimate_prices_from_the_book_and_flags_misses() {
    // Real provider names. The vocabulary is open since M8 — "a"/"o" would key and look up
    // consistently now — but the fixture stays realistic: the runner has no pricing authority of
    // its own, it asks the same book ingest does, and a test that reads like production traffic
    // is the one that keeps noticing when that stops being true.
    let prices = vec![
        price("openai", "m", 1_000.0, 1_000.0),
        price("anthropic", "j", 1_000.0, 1_000.0),
    ];
    // $1000/Mtok both ways ⇒ a 1k-in/0.5k-out generation is $1.5; a 1.5k/0.4k judge call $1.9.
    let e = estimate_compare(
        KEYED,
        &prices,
        &[target("openai", "m")],
        2,
        (1, 1),
        ("anthropic", "j"),
        true,
    );
    assert!(
        (e.usd - (2.0 * 1.5 + 2.0 * 1.9)).abs() < 1e-9,
        "got {}",
        e.usd
    );
    assert!(e.unpriced.is_empty());
    // An unpriced target contributes $0 — so the estimate is a LOWER bound and says so.
    let e = estimate_compare(
        KEYED,
        &prices,
        &[target("google", "yy")],
        2,
        (1, 1),
        ("anthropic", "j"),
        true,
    );
    assert_eq!(
        e.unpriced.iter().cloned().collect::<Vec<_>>(),
        vec!["google/yy".to_string()]
    );
    assert!(
        e.line().contains("≥$"),
        "an unpriced matrix must not print a tilde estimate"
    );
}

#[test]
fn budget_zero_or_negative_is_unlimited() {
    for l in [0.0, -1.0, f64::NAN] {
        let b = Budget::new(l);
        b.spend(Metering::Paid, 1_000_000.0);
        assert!(!b.exhausted(), "limit {l} must disable the ceiling");
        assert_eq!(b.limit_usd(), None);
    }
}

#[test]
fn budget_exhausts_at_the_ceiling_and_records_the_halt() {
    let b = Budget::new(1.0);
    b.spend(Metering::Paid, 0.4);
    assert!(!b.exhausted());
    assert!((b.spent_usd() - 0.4).abs() < 1e-9);
    b.spend(Metering::Paid, 0.6);
    assert!(
        b.exhausted(),
        "spend == limit is exhausted (the next case would overshoot)"
    );
    // Exhausted alone isn't "partial" — a run that spent its last cent on the LAST case is
    // complete. Only skipping work marks it.
    assert!(!b.halted());
    b.halt();
    assert!(b.halted());
}

#[test]
fn budget_is_safe_under_concurrent_cells() {
    // 32 threads each spending $0.10 against a $1 ceiling: the counter must not race, and once
    // the ceiling is crossed every later check must agree.
    let b = Budget::new(1.0);
    std::thread::scope(|s| {
        for _ in 0..32 {
            s.spawn(|| {
                if !b.exhausted() {
                    b.spend(Metering::Paid, 0.10);
                } else {
                    b.halt();
                }
            });
        }
    });
    assert!(b.exhausted());
    assert!(b.halted(), "at least one cell must have been skipped");
    // Every dollar is accounted for: 10 spends land before the ceiling, and each thread spends
    // at most once, so the total is a multiple of $0.10 in [$1.00, $3.20].
    let spent = b.spent_usd();
    assert!((1.0..=3.2).contains(&spent), "got {spent}");
}

/// **Found by Lab #1.** A matrix whose targets and judge run on subscription seats bills nothing,
/// and its list price used to count as spend: at about $0.32 a judged call the default ceiling
/// would have halted a four-target run after two.
#[test]
fn seat_calls_never_reach_the_ceiling_and_are_still_counted() {
    let b = Budget::new(1.0);
    b.spend(Metering::Seat, 40.0);
    assert!(
        !b.exhausted(),
        "a seat bills nothing, so it exhausts nothing"
    );
    assert_eq!(b.spent_usd(), 0.0);
    assert!(
        (b.seat_usd() - 40.0).abs() < 1e-9,
        "and it is still reported"
    );
    b.spend(Metering::Paid, 1.0);
    assert!(b.exhausted(), "paid dollars bind exactly as before");
    assert!((b.seat_usd() - 40.0).abs() < 1e-9);
}

/// The estimate keeps the same two columns: a seat target's list price is beside the paid total,
/// never inside it, and never a reason to refuse the run.
#[test]
fn the_estimate_counts_seat_calls_apart_from_paid_ones() {
    // `codex` is a seat whatever the environment holds; `openai` is always billed.
    let prices = vec![
        price("codex", "gpt-x", 1_000.0, 1_000.0),
        price("openai", "m", 1_000.0, 1_000.0),
        price("openai", "j", 1_000.0, 1_000.0),
    ];
    let targets = [target("codex", "gpt-x"), target("openai", "m")];
    let e = estimate_compare(KEYED, &prices, &targets, 10, (1, 1), ("openai", "j"), true);
    assert_eq!((e.gen_calls, e.judge_calls), (20, 20));
    assert_eq!(e.seat_calls, 10, "the codex target's generations");
    assert!((e.seat_usd - 10.0 * 1.5).abs() < 1e-9, "{}", e.seat_usd);
    // Paid: 10 openai generations at $1.5 and all 20 judge calls at $1.9.
    assert!((e.usd - (15.0 + 38.0)).abs() < 1e-9, "{}", e.usd);
    assert!(e
        .line()
        .contains("10 of those call(s) run on a subscription seat"));
    assert!(
        e.over(50.0) && !e.over(60.0),
        "only paid dollars are compared"
    );

    // A matrix generated and judged entirely on seats is free of the ceiling at any price.
    let all_seat = estimate_compare(
        KEYED,
        &[price("codex", "gpt-x", 1e9, 1e9)],
        &[target("codex", "gpt-x")],
        100,
        (1, 1),
        ("codex", "gpt-x"),
        true,
    );
    assert_eq!(all_seat.usd, 0.0);
    assert_eq!(all_seat.seat_calls, 200);
    assert!(!all_seat.over(0.01));
}

/// An unpriced seat model undercounts no bill, so it does not turn the paid total into a lower
/// bound; an unpriced paid model still does.
#[test]
fn an_unpriced_seat_model_is_not_a_lower_bound_warning() {
    let e = estimate_compare(
        KEYED,
        &[],
        &[target("codex", "gpt-x")],
        2,
        (1, 1),
        ("o", "j"),
        false,
    );
    assert!(e.unpriced.is_empty(), "{:?}", e.unpriced);
    assert!(e.dollars().starts_with('~'));
}

/// An HTTP target is the operator's own endpoint, paid whatever its provider label says.
#[test]
fn an_http_target_is_never_a_seat() {
    let http: BenchTarget = serde_json::from_value(json!({
        "provider": "codex", "model": "svc", "kind": { "type": "http", "url": "https://x/y" },
    }))
    .unwrap();
    assert_eq!(metering_of_target(SEATED, &http), Metering::Paid);
    assert_eq!(
        metering_of_target(KEYED, &target("codex", "gpt-x")),
        Metering::Seat
    );
}

/// An agent target (track residue) runs its harness's CLI, so it is metered as that provider:
/// the `claude-code` harness is a seat with no key and paid with one, never paid by default.
#[test]
fn an_agent_target_is_metered_as_its_harness_provider() {
    let agent: BenchTarget = serde_json::from_value(json!({
        "provider": "claude", "model": "sonnet",
        "kind": { "type": "agent", "harness": "claude-code", "config": ["CLAUDE.md"] },
    }))
    .unwrap();
    assert_eq!(metering_of_target(SEATED, &agent), Metering::Seat);
    assert_eq!(metering_of_target(KEYED, &agent), Metering::Paid);
}

/// The Lab's own matrix: Claude targets and a Claude judge with no API key in the environment.
/// Every call is a seat call, and the same matrix under a key is every dollar of it paid.
#[test]
fn a_claude_matrix_is_all_seat_without_a_key_and_all_paid_with_one() {
    let prices = vec![price("anthropic", "opus", 1_000.0, 1_000.0)];
    let targets = [target("claude", "opus")];
    let on = |routing| {
        estimate_compare(
            routing,
            &prices,
            &targets,
            36,
            (1, 1),
            ("anthropic", "opus"),
            true,
        )
    };
    let (seated, keyed) = (on(SEATED), on(KEYED));
    assert_eq!((seated.usd, seated.seat_calls), (0.0, 72));
    assert!(
        !seated.over(0.01),
        "a seat run is never refused for its list price"
    );
    assert_eq!(keyed.seat_calls, 0);
    assert!(
        (keyed.usd - seated.seat_usd).abs() < 1e-9,
        "the same list price, billed"
    );
    assert!(keyed.over(25.0));
}
