//! Tests for [`super`]'s seat/paid split (DECISIONS D35): two columns in the estimate, two ledgers
//! in the live budget, one ceiling on the paid one.

use super::tests::{price, target, KEYED, SEATED};
use super::*;
use serde_json::json;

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
    let e = estimate_compare(KEYED, &prices, &targets, 10, (1, 1), Some(("openai", "j")));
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
        Some(("codex", "gpt-x")),
    );
    assert_eq!(all_seat.usd, 0.0);
    assert_eq!(all_seat.seat_calls, 200);
    assert!(!all_seat.over(0.01));
}

/// An unpriced seat model undercounts no bill, so it does not turn the paid total into a lower
/// bound; an unpriced paid model still does.
#[test]
fn an_unpriced_seat_model_is_not_a_lower_bound_warning() {
    let e = estimate_compare(KEYED, &[], &[target("codex", "gpt-x")], 2, (1, 1), None);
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

/// `--bare` sends `claude -p` to the key (or refuses without one), never to the subscription login:
/// main's 25a765d rule, carried by the same routing the estimate reads.
#[test]
fn a_bare_engine_meters_no_claude_call_as_a_seat() {
    let bare = Routing {
        anthropic_api_key: false,
        bare: true,
    };
    let prices = vec![price("anthropic", "opus", 1_000.0, 1_000.0)];
    let e = estimate_compare(
        bare,
        &prices,
        &[target("claude", "opus")],
        4,
        (1, 1),
        Some(("anthropic", "opus")),
    );
    assert_eq!(e.seat_calls, 0);
    assert!(e.usd > 0.0 && e.over(0.01), "every call is paid: {}", e.usd);
    assert_eq!(
        metering_of_target(bare, &target("codex", "gpt-x")),
        Metering::Seat,
        "--bare does not touch Codex: its adapter strips the keys"
    );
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
            Some(("anthropic", "opus")),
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
