//! Tests for [`super`]: the pre-flight estimate and the live ceiling. The seat/paid split has its
//! own file, `tests_seat.rs`.

use super::*;
use serde_json::json;

/// Every API billed: a key routes Anthropic to the Messages API, as in a paid deployment.
pub(super) const KEYED: Routing = Routing {
    anthropic_api_key: true,
    bare: false,
};
/// No key: `claude -p` answers Anthropic models on the seat.
pub(super) const SEATED: Routing = Routing {
    anthropic_api_key: false,
    bare: false,
};

pub(super) fn price(provider: &str, model: &str, i: f64, o: f64) -> ModelPriceRow {
    serde_json::from_value(json!({
        "provider": provider, "model": model, "input_per_mtok": i, "output_per_mtok": o,
    }))
    .unwrap()
}

pub(super) fn target(provider: &str, model: &str) -> BenchTarget {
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
        Some(("o", "j")),
    );
    let suffixed = estimate_compare(
        KEYED,
        &prices,
        &[target("anthropic", "opus@xhigh")],
        1,
        (1, 1),
        Some(("o", "j")),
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
        Some(("o", "j")),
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
    let e = estimate_compare(KEYED, &prices, &[target("openai", "m")], 30, (3, 1), None);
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
        Some(("anthropic", "j")),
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
        Some(("anthropic", "j")),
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

/// Lab #1: a matrix judged on a seat was about to halt on list-price dollars nobody spent. A seat's
/// share of the estimate is reported apart and never compared to the ceiling; a metered call is
/// charged exactly as before.
#[test]
fn a_seat_call_is_reported_at_list_price_and_never_charged() {
    let prices = vec![
        price("openai", "m", 1_000.0, 1_000.0),
        price("anthropic", "j", 1_000.0, 1_000.0),
    ];
    // `SEATED`: Anthropic answers on `claude -p` (no key), Codex is always a seat.
    // A metered target judged on a seat: generation is money, judging is list price.
    let e = estimate_compare(
        SEATED,
        &prices,
        &[target("openai", "m")],
        2,
        (1, 1),
        Some(("anthropic", "j")),
    );
    assert!((e.usd - 2.0 * 1.5).abs() < 1e-9, "money: {}", e.usd);
    assert!(
        (e.seat_usd - 2.0 * 1.9).abs() < 1e-9,
        "seat: {}",
        e.seat_usd
    );
    assert!(
        e.line().contains("seat (list price) ~$3.80"),
        "{}",
        e.line()
    );
    // Nothing metered: the pre-flight has no money to hold to --max-cost.
    let e = estimate_compare(
        SEATED,
        &prices,
        &[target("codex", "m")],
        2,
        (1, 1),
        Some(("anthropic", "j")),
    );
    assert_eq!(e.usd, 0.0);
    // An HTTP target is the operator's endpoint whatever provider it names.
    let http: BenchTarget = serde_json::from_value(json!({
        "provider": "anthropic", "model": "j", "kind": { "type": "http", "url": "http://x" }
    }))
    .unwrap();
    assert_eq!(metering_of_target(SEATED, &http), Metering::Paid);
    assert_eq!(
        metering_of_target(SEATED, &target("anthropic", "j")),
        Metering::Seat
    );

    // Live: seat list price never reaches the ceiling; metered spend does, exactly as before.
    let b = Budget::new(1.0);
    b.spend(Metering::Seat, 50.0);
    assert!(!b.exhausted(), "a seat call spends no money");
    assert_eq!(b.spent_usd(), 0.0);
    assert!((b.seat_usd() - 50.0).abs() < 1e-9);
    b.spend(Metering::Paid, 1.0);
    assert!(b.exhausted());
    assert!((b.spent_usd() - 1.0).abs() < 1e-9);
}
