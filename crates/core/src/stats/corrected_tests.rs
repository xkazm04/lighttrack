use super::*;
use crate::lab_fixture::{LabCell, LabFixture};
use crate::stats::paired_z;

fn cells(of: &[&LabCell], labelled: impl Fn(usize) -> bool) -> Vec<Cell> {
    of.iter()
        .enumerate()
        .map(|(i, c)| Cell {
            judge_pass: c.judge_pass,
            human_pass: labelled(i).then_some(c.human_pass),
        })
        .collect()
}

/// Every cell labelled: the corrected rate is the human rate exactly, and the interval has no
/// width.
#[test]
fn full_labels_give_the_human_rate_with_no_width() {
    let f = LabFixture::load();
    for (target, judged, human) in [
        ("claude/haiku@low", 0.750, 0.583),
        ("claude/sonnet@low", 0.833, 0.667),
        ("claude/opus@low", 0.889, 0.806),
        ("codex/gpt-5.6-sol@low", 0.806, 0.722),
    ] {
        let e = corrected_rate(target, "run", &cells(&f.target_cells(target), |_| true));
        assert_eq!(e.status, CorrectedStatus::Ok, "{target}");
        assert_eq!((e.n_cells, e.n_labels), (36, 36));
        assert!((e.judged_rate - judged).abs() < 5e-4, "{target} {e:?}");
        let rate = e.corrected_rate.expect("rate");
        assert!((rate - human).abs() < 5e-4, "{target} {e:?}");
        assert_eq!((e.lo, e.hi), (Some(rate), Some(rate)), "{target}");
        assert!(e.more_labels_for.is_none());
    }
}

#[test]
fn nine_labels_report_and_do_not_estimate() {
    let f = LabFixture::load();
    let t = f.target_cells("claude/haiku@low");
    let e = corrected_rate("t", "r", &cells(&t, |i| i < 9));
    assert_eq!(e.status, CorrectedStatus::InsufficientLabels);
    assert_eq!(e.n_labels, 9);
    assert!(e.corrected_rate.is_none() && e.lo.is_none() && e.more_labels_for.is_none());
    assert!(
        (e.judged_rate - 0.75).abs() < 1e-9,
        "the judged rate is still reported"
    );
}

/// Labels only where the judge passed: the judge-fail side is unchecked, and assuming the judge
/// right there would be the whole error this estimator exists to remove.
#[test]
fn a_side_with_cells_and_no_label_gives_no_number() {
    let f = LabFixture::load();
    let t = f.target_cells("claude/haiku@low");
    let e = corrected_rate("t", "r", &cells(&t, |i| t[i].judge_pass));
    assert_eq!(e.n_labels, 27);
    assert_eq!(e.status, CorrectedStatus::StratumUnlabelled);
    assert!(e.corrected_rate.is_none());
}

/// Ten labels that all agree with the judge still leave an interval: plus-two.
#[test]
fn ten_agreeing_labels_do_not_claim_zero_error() {
    let mut cs: Vec<Cell> = (0..30)
        .map(|i| Cell {
            judge_pass: true,
            human_pass: (i < 10).then_some(true),
        })
        .collect();
    cs.push(Cell {
        judge_pass: false,
        human_pass: Some(false),
    });
    let e = corrected_rate("t", "r", &cs);
    let (rate, lo) = (e.corrected_rate.unwrap(), e.lo.unwrap());
    assert!((rate - 30.0 / 31.0).abs() < 1e-9);
    assert!(rate - lo > 0.05, "the interval has width: {e:?}");
    assert!(
        lo >= 10.0 / 31.0,
        "never below what the labels already settle: {e:?}"
    );
    assert_eq!(
        e.hi,
        Some(rate),
        "nothing unlabelled can raise an all-pass side"
    );
    let more = e.more_labels_for.expect("a forecast");
    assert!(
        more.labels >= 1 && more.labels <= 20,
        "never more than are left: {more:?}"
    );
}

struct Rng(u64);
impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        (((z ^ (z >> 31)) as u128 * n as u128) >> 64) as usize
    }
    /// `k` distinct members of `from`.
    fn pick(&mut self, from: &[usize], k: usize) -> Vec<usize> {
        let mut pool = from.to_vec();
        (0..k.min(pool.len()))
            .map(|_| pool.swap_remove(self.below(pool.len())))
            .collect()
    }
}

/// Coverage at sprint sizes. Labels are drawn the way a sprint draws them (half from each side of
/// the judge, all of a side that is smaller), 2,000 times per target and size, and the 95%
/// interval must contain the full-label rate in at least 95% of draws (the design asked for 93%;
/// the plain normal interval reached 91.5% on sonnet at 24). The interval must also contain its
/// own point estimate, every draw.
#[test]
fn the_interval_covers_the_full_label_rate_at_sprint_sizes() {
    let f = LabFixture::load();
    let mut rng = Rng(0x5EED);
    for n in [12usize, 24] {
        for target in &f.targets {
            let t = f.target_cells(target);
            let truth = t.iter().filter(|c| c.human_pass).count() as f64 / t.len() as f64;
            let side = |pass: bool| -> Vec<usize> {
                (0..t.len()).filter(|i| t[*i].judge_pass == pass).collect()
            };
            let (fails, passes) = (side(false), side(true));
            let mut covered = 0;
            const DRAWS: usize = 2000;
            for _ in 0..DRAWS {
                let mut labelled = rng.pick(&fails, n / 2);
                let rest = n - labelled.len();
                labelled.extend(rng.pick(&passes, rest));
                let e = corrected_rate("t", "r", &cells(&t, |i| labelled.contains(&i)));
                assert_eq!(e.status, CorrectedStatus::Ok);
                let rate = e.corrected_rate.unwrap();
                assert!(e.lo.unwrap() <= rate && rate <= e.hi.unwrap(), "{e:?}");
                if e.lo.unwrap() - 1e-12 <= truth && truth <= e.hi.unwrap() + 1e-12 {
                    covered += 1;
                }
            }
            let coverage = covered as f64 / DRAWS as f64;
            assert!(coverage >= 0.95, "{target} at {n} labels: {coverage}");
        }
    }
}

/// The paired test on labels, baseline opus, every case labelled for both: the existing paired z
/// on per-case human differences.
#[test]
fn paired_on_labels_against_opus() {
    let f = LabFixture::load();
    let human = |target: &str| -> Vec<f64> {
        f.target_cells(target)
            .iter()
            .map(|c| f64::from(u8::from(c.human_pass)))
            .collect()
    };
    let base = human("claude/opus@low");
    for (target, delta, z) in [
        ("claude/sonnet@low", -0.139, -2.38),
        ("claude/haiku@low", -0.222, -3.16),
    ] {
        let d: Vec<f64> = human(target)
            .iter()
            .zip(&base)
            .map(|(a, b)| a - b)
            .collect();
        let (mean, got_z, _) = paired_z(&d).expect("paired");
        assert!((mean - delta).abs() < 5e-4, "{target}: {mean}");
        assert!((got_z - z).abs() < 5e-3, "{target}: {got_z}");
    }
}

/// The same check under the sampler a label session really uses: half the budget from each side
/// of the judge over the whole comparison, spread across cases, so no target's labels are a
/// simple random draw of its own cells. Every row that reports `ok` must still contain its
/// target's full-label rate, and the spread rule must not pull the estimate one way.
#[test]
fn rows_from_a_label_session_still_cover() {
    use crate::case_key::case_key;
    use crate::label_queue::{sample, Candidate};
    use std::collections::HashSet;

    let f = LabFixture::load();
    let candidates: Vec<Candidate> = f
        .cells
        .iter()
        .enumerate()
        .map(|(i, c)| Candidate {
            score_id: format!("{i:03}"),
            case_key: case_key("bench", c.case_index),
            judge_pass: c.judge_pass,
        })
        .collect();
    for budget in [40u32, 80] {
        let (mut ok, mut covered, mut bias) = (0usize, 0usize, 0.0f64);
        for seed in 0..500 {
            let asked: HashSet<usize> = sample(&candidates, budget, &format!("session-{seed}"))
                .iter()
                .map(|q| q.score_id.parse().expect("an index"))
                .collect();
            for target in &f.targets {
                let of_target = f
                    .cells
                    .iter()
                    .enumerate()
                    .filter(|(_, c)| &c.target == target);
                let cells: Vec<Cell> = of_target
                    .clone()
                    .map(|(i, c)| Cell {
                        judge_pass: c.judge_pass,
                        human_pass: asked.contains(&i).then_some(c.human_pass),
                    })
                    .collect();
                let truth =
                    of_target.filter(|(_, c)| c.human_pass).count() as f64 / cells.len() as f64;
                let e = corrected_rate("t", "r", &cells);
                if e.status != CorrectedStatus::Ok {
                    continue;
                }
                ok += 1;
                bias += e.corrected_rate.unwrap() - truth;
                if e.lo.unwrap() - 1e-12 <= truth && truth <= e.hi.unwrap() + 1e-12 {
                    covered += 1;
                }
            }
        }
        assert!(
            ok >= 1000,
            "budget {budget}: only {ok} rows had enough labels"
        );
        let (coverage, bias) = (covered as f64 / ok as f64, bias / ok as f64);
        assert!(coverage >= 0.95, "budget {budget}: coverage {coverage}");
        assert!(bias.abs() < 0.03, "budget {budget}: mean error {bias}");
    }
}
