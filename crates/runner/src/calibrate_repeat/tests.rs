//! Flip arithmetic, per-dimension measurement and the `--repeat` refusals.

use super::*;

fn runs(items: &[&[Option<f64>]]) -> Vec<Vec<Option<f64>>> {
    items.iter().map(|i| i.to_vec()).collect()
}

#[test]
fn all_same_verdicts_flip_nothing() {
    // Scores move but never cross the threshold: no flip.
    let r = runs(&[&[Some(0.9), Some(0.8)], &[Some(0.1), Some(0.3)]]);
    let f = flips(&r, 2, 0.7);
    assert_eq!((f.items, f.flipped, f.excluded), (2, 0, 0));
    assert_eq!(f.rate(), Some(0.0));
    assert_eq!(
        f.line(),
        "repeatability: 0/2 items flipped (0%) over 2 runs"
    );
}

#[test]
fn one_flip_among_four() {
    let r = runs(&[
        &[Some(0.9), Some(0.9)],
        &[Some(0.75), Some(0.65)],
        &[Some(0.2), Some(0.2)],
        &[Some(0.7), Some(0.7)],
    ]);
    let f = flips(&r, 2, 0.7);
    assert_eq!((f.items, f.flipped), (4, 1));
    assert_eq!(
        f.repeatability(),
        Some(Repeatability {
            repeats: 2,
            items: 4,
            flipped: 1,
            flip_rate: 0.25
        })
    );
}

#[test]
fn every_item_flipping() {
    let r = runs(&[&[Some(0.9), Some(0.1)], &[Some(0.1), Some(0.9)]]);
    let f = flips(&r, 2, 0.5);
    assert_eq!((f.items, f.flipped), (2, 2));
    assert!(
        f.line().contains("2/2 items flipped (100%)"),
        "{}",
        f.line()
    );
}

#[test]
fn a_failed_run_excludes_the_item_and_is_counted_apart() {
    let r = runs(&[
        &[Some(0.9), None, Some(0.9)],
        &[Some(0.9), Some(0.2), Some(0.9)],
        &[Some(0.9), Some(0.9)], // short: fewer runs than asked
    ]);
    let f = flips(&r, 3, 0.7);
    assert_eq!((f.items, f.flipped, f.excluded), (1, 1, 2));
    assert!(f.line().ends_with("excluded: 2"), "{}", f.line());
    // Nothing measured in every run: no repeatability to record.
    let none = flips(&runs(&[&[None, Some(0.9)]]), 2, 0.7);
    assert_eq!(none.repeatability(), None);
    assert!(none.line().contains("no item"), "{}", none.line());
}

#[test]
fn a_flip_late_in_five_runs_counts_the_same_as_in_two() {
    let two = flips(&runs(&[&[Some(0.9), Some(0.6)]]), 2, 0.7);
    let five = flips(
        &runs(&[&[Some(0.9), Some(0.9), Some(0.9), Some(0.9), Some(0.6)]]),
        5,
        0.7,
    );
    assert_eq!((two.flipped, five.flipped), (1, 1));
    assert_eq!(five.repeats, 5);
    assert!(five.line().ends_with("over 5 runs"), "{}", five.line());
    // Five steady runs: no flip.
    let steady = flips(&runs(&[&[Some(0.8); 5]]), 5, 0.7);
    assert_eq!(steady.flipped, 0);
}

fn judged(overall: f64, dims: &[(&str, Option<f64>)]) -> std::result::Result<Judged, String> {
    Ok(Judged {
        overall,
        cost: 0.0,
        dims: dims.iter().map(|(k, v)| (k.to_string(), *v)).collect(),
        reasoning: None,
    })
}

#[test]
fn dimensions_are_measured_apart_and_deterministic_ones_are_left_out() {
    let rubric: Rubric = serde_json::from_value(json!({
        "name": "r",
        "dimensions": [
            {"key": "containment", "description": "c"},
            {"key": "format", "description": "f", "kind": "regex", "check": {"pattern": "x"}}
        ]
    }))
    .unwrap();
    let runs: Vec<ItemRuns> = vec![
        vec![
            judged(0.9, &[("containment", Some(0.9)), ("format", Some(1.0))]),
            judged(0.9, &[("containment", Some(0.4)), ("format", Some(1.0))]),
        ],
        vec![
            judged(0.2, &[("containment", None), ("format", Some(0.0))]),
            Err("judge output unparseable".into()),
        ],
    ];
    let rep = measure(&runs, 2, 0.7, Some(&rubric));
    assert_eq!((rep.overall.items, rep.overall.flipped), (1, 0));
    assert_eq!(rep.overall.excluded, 1, "the failed run excludes item 2");
    assert_eq!(rep.dimensions.len(), 1, "regex dimensions cannot flip");
    let (k, f) = &rep.dimensions[0];
    assert_eq!(k, "containment");
    assert_eq!((f.items, f.flipped, f.excluded), (1, 1, 1));
    assert_eq!(rep.json()["dimensions"]["containment"]["flipped"], 1);
}

#[test]
fn repeat_outside_2_to_10_is_a_usage_error() {
    use clap::Parser;
    let parse = |n: &str| {
        crate::cli::Cli::try_parse_from([
            "lt-runner",
            "calibrate",
            "--file",
            "f.jsonl",
            "--rubric",
            "r",
            "--repeat",
            n,
        ])
    };
    for bad in ["0", "1", "11"] {
        assert!(parse(bad).is_err(), "--repeat {bad} must be refused");
    }
    for ok in ["2", "10"] {
        assert!(parse(ok).is_ok(), "--repeat {ok} is in range");
    }
}

#[test]
fn repeat_refuses_averaged_draws_batching_and_the_sentinel() {
    assert!(refuse_incompatible(None, 5, Some(4), true, true).is_ok());
    assert!(refuse_incompatible(Some(3), 1, None, false, false).is_ok());
    let e = refuse_incompatible(Some(3), 2, None, false, false).unwrap_err();
    assert!(e.to_string().contains("different instrument"), "{e}");
    assert!(refuse_incompatible(Some(3), 1, Some(4), false, false).is_err());
    assert!(refuse_incompatible(Some(3), 1, None, true, false).is_err());
    assert!(refuse_incompatible(Some(3), 1, None, false, true).is_err());
}
