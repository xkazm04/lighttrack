//! Tests for [`super`]: the agreement of a judge at a pass line, and the digest of a split.

use super::*;
use crate::case_key::case_key;
use crate::lab_fixture::LabFixture;

fn fixture_pairs() -> Vec<ForgePair> {
    LabFixture::load()
        .cells
        .iter()
        .enumerate()
        .map(|(i, c)| ForgePair {
            subject: format!("score:{i}"),
            case_key: case_key("bench", c.case_index),
            human: f64::from(u8::from(c.human_pass)),
            judge: c.overall,
        })
        .collect()
}

/// The overall verdict of the recorded run, all 144 pairs, read at each pass line.
#[test]
fn kappa_by_threshold_on_the_recorded_run() {
    let pairs = fixture_pairs();
    for (line, want) in [
        (0.5, 0.5365),
        (0.7, 0.5814),
        (0.75, 0.6091),
        (0.8, 0.5934),
        (0.85, 0.6766),
        (0.9, 0.6967),
        (0.95, 0.6113),
    ] {
        let got = kappa_at(&pairs, 0.8, line);
        let k = got.kappa.expect("kappa");
        assert!((k - want).abs() < 1e-4, "at {line}: {k}");
        assert_eq!(got.n, 144);
        let (lo, hi) = (got.kappa_lo.expect("lo"), got.kappa_hi.expect("hi"));
        assert!(lo <= k && k <= hi, "at {line}: {lo} {k} {hi}");
    }
    let stock = kappa_at(&pairs, 0.8, 0.8).table.expect("table");
    let t = (
        stock.pass_pass,
        stock.pass_fail,
        stock.fail_pass,
        stock.fail_fail,
    );
    assert_eq!(t, (98.0, 20.0, 2.0, 24.0));
}

/// The digest names a set of pairs: order does not matter, a changed human answer does.
#[test]
fn the_digest_follows_the_pairs_and_not_their_order() {
    let mut pairs = fixture_pairs();
    let d = pairs_digest(&pairs, 0.8);
    assert_eq!(d.len(), 64);
    pairs.reverse();
    assert_eq!(pairs_digest(&pairs, 0.8), d);
    pairs[0].human = 1.0 - pairs[0].human;
    assert_ne!(pairs_digest(&pairs, 0.8), d);
    pairs.pop();
    assert_ne!(pairs_digest(&pairs, 0.8), d);
}

#[test]
fn the_default_candidates_are_ten_lines_from_half_to_ninety_five() {
    let t = default_thresholds();
    assert_eq!(t.len(), 10);
    assert!((t[0] - 0.5).abs() < 1e-12 && (t[9] - 0.95).abs() < 1e-12);
}

fn trial() -> JudgeTrial {
    JudgeTrial {
        id: "t1".into(),
        project_id: "p".into(),
        split_id: "s".into(),
        kind: JudgeTrialKind::Threshold,
        candidate: serde_json::json!({ "threshold": 0.9 }),
        half: SplitHalf::Train,
        kappa: 0.7,
        kappa_lo: None,
        kappa_hi: None,
        n: 70,
        evidence: None,
        cost_usd: Some(0.0),
        created_at: Timestamp::now(),
    }
}

fn half(kappa: Option<f64>) -> HalfKappa {
    HalfKappa {
        threshold: 0.8,
        n: 70,
        kappa,
        kappa_lo: None,
        kappa_hi: None,
        table: None,
    }
}

/// Better means strictly more agreement on the sealed half. A tie, a loss, and a half where
/// either side could not be measured are all `not_better`.
#[test]
fn better_needs_a_strictly_higher_sealed_kappa() {
    let verdict = |stock, tuned| JudgeForgeResult::new(&trial(), half(stock), half(tuned), 0);
    assert_eq!(verdict(Some(0.5), Some(0.6)).verdict, ForgeVerdict::Better);
    assert_eq!(
        verdict(Some(0.5), Some(0.5)).verdict,
        ForgeVerdict::NotBetter
    );
    assert_eq!(
        verdict(Some(0.6), Some(0.5)).verdict,
        ForgeVerdict::NotBetter
    );
    assert_eq!(verdict(None, Some(0.9)).verdict, ForgeVerdict::NotBetter);
    assert_eq!(verdict(Some(0.1), None).verdict, ForgeVerdict::NotBetter);
    let r = verdict(Some(0.5), Some(0.6));
    assert!((r.difference.expect("difference") - 0.1).abs() < 1e-12);
}
