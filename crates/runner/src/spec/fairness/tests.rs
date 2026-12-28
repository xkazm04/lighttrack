//! The parts that need no server: the trials file, the names on the command line, the warnings and
//! the words of the report. The real binary against a stub is `tests/fairness.rs`.

use std::path::Path;

use clap::Parser;
use lighttrack_core::{CaseTrials, FairnessBand};

use super::{assess, exit_code, find, pair_warnings, parse_band, recorded, report};
use crate::cli::{Cli, Cmd, SpecCmd};
use crate::spec::parse::from_str;

fn rows(case: &str, side: &str, passes: usize, trials: usize) -> String {
    (0..trials)
        .map(|i| {
            format!(
                "{{\"case\":\"{case}\",\"side\":\"{side}\",\"pass\":{}}}\n",
                i < passes
            )
        })
        .collect()
}

#[test]
fn a_trials_file_is_counted_per_case_and_side_in_file_order() {
    let text = rows("b", "target", 3, 8)
        + "\n"
        + &rows("a", "reference", 8, 8)
        + &rows("b", "reference", 7, 8);
    let t = recorded::count(&text, &[]).expect("counts");
    assert_eq!(
        t,
        [
            CaseTrials {
                case: "b".into(),
                target_passes: 3,
                target_trials: 8,
                reference_passes: 7,
                reference_trials: 8,
            },
            // No target row at all: zero trials, not zero passes of eight.
            CaseTrials {
                case: "a".into(),
                target_passes: 0,
                target_trials: 0,
                reference_passes: 8,
                reference_trials: 8,
            },
        ]
    );
    let only = recorded::count(&text, &["a".to_string()]).expect("one case");
    assert_eq!(only.len(), 1);
    assert_eq!(only[0].case, "a");
}

#[test]
fn a_trials_file_that_could_be_misread_is_refused_by_line() {
    let bad = |text: &str, only: &[String], needle: &str| {
        let e = recorded::count(text, only).expect_err(needle).to_string();
        assert!(e.contains(needle), "wanted `{needle}` in: {e}");
    };
    let good = rows("a", "target", 1, 1);
    // A crash written as a failure is the mistake the format exists to prevent.
    let crash = r#"{"case":"a","side":"target","pass":false,"error":"timeout"}"#;
    bad(
        &format!("{good}{crash}"),
        &[],
        "line 2: unknown field `error`",
    );
    bad(crash, &[], "a trial that crashed is left out");
    bad(
        r#"{"case":"a","side":"target"}"#,
        &[],
        "missing field `pass`",
    );
    bad(r#"{"case":"a","side":"target","pass":null}"#, &[], "line 1");
    bad(
        r#"{"case":"a","side":"judge","pass":true}"#,
        &[],
        "`target` or `reference`",
    );
    bad(
        r#"{"case":" ","side":"target","pass":true}"#,
        &[],
        "`case` is empty",
    );
    bad("\n\n", &[], "no trials");
    bad(&good, &["zz".to_string()], "no trial names case 'zz'");
}

#[test]
fn a_band_is_read_as_min_max() {
    assert_eq!(parse_band("1-5"), Ok((1, 5)));
    assert_eq!(parse_band(" 2 - 3 "), Ok((2, 3)));
    for bad in ["5", "", "a-b", "1-", "-1-5", "1..5"] {
        let e = parse_band(bad).expect_err(bad);
        assert!(e.contains("MIN-MAX"), "{e}");
    }
}

fn spec(judge: &str, kind: &str, targets: &str) -> crate::spec::ResolvedSpec {
    let text = format!(
        "name: s\njudge: {judge}\nrubric:\n  dimensions: [ {{ key: ok, description: ok, kind: {kind}, weight: 1 }} ]\ntargets:\n{targets}cases:\n  - {{ id: c1, input: hi, expected: hi }}\n"
    );
    from_str(&text, Path::new(".")).expect("a spec")
}

const PAIR: &str = "  - { label: small, provider: openai, model: gpt-4o-mini }\n  - { label: big, provider: openai, model: gpt-4o }\n  - { label: big-high, provider: openai, model: gpt-4o, effort: high }\n  - { label: big-gw, provider: openrouter, model: openai/gpt-4o }\n  - { label: claude, provider: anthropic, model: claude-opus-4-1 }\n";

#[test]
fn the_pair_is_warned_about_when_it_cannot_show_what_it_is_read_to_show() {
    let warn = |judge: &str, kind: &str, a: &str, b: &str| {
        let s = spec(judge, kind, PAIR);
        let pair = [
            find(&s, a, "--target").expect(a),
            find(&s, b, "--reference").expect(b),
        ];
        pair_warnings(&s, judge, pair).join("\n")
    };
    // A judge of another family over two different models: nothing to say.
    assert_eq!(warn("anthropic/claude-opus-4-1", "llm", "small", "big"), "");
    // The same model, at another effort or through a gateway, is still the same model.
    for other in ["big", "big-high", "big-gw"] {
        let w = warn("anthropic/claude-opus-4-1", "llm", "big", other);
        assert!(w.contains("are the same model"), "{other}: {w}");
    }
    // The judge's family is named for the side it matches, and only that one.
    let w = warn("openai/gpt-5", "llm", "small", "claude");
    assert!(
        w.contains("SELF-PREFERENCE") && w.contains("the target small"),
        "{w}"
    );
    assert!(!w.contains("the reference"), "{w}");
    let w = warn("openai/gpt-5", "llm", "claude", "big");
    assert!(
        w.contains("the reference big") && !w.contains("the target"),
        "{w}"
    );
    // A rubric no model judges has no judge to favour anybody.
    assert_eq!(warn("openai/gpt-5", "exact", "small", "big"), "");
}

#[test]
fn a_side_is_found_by_label_and_refused_by_name() {
    let s = spec("opus", "exact", PAIR);
    let e = find(&s, "huge", "--reference")
        .expect_err("unknown")
        .to_string();
    assert!(
        e.contains("--reference") && e.contains("'huge'") && e.contains("big-gw"),
        "{e}"
    );
    let twins = "  - { provider: openai, model: gpt-4o }\n  - { provider: openai, model: gpt-4o, effort: low }\n";
    let s = spec("opus", "exact", twins);
    let e = find(&s, "gpt-4o", "--target")
        .expect_err("ambiguous")
        .to_string();
    assert!(e.contains("more than one target"), "{e}");
    assert!(find(&s, "openai/gpt-4o@low", "--target").is_ok());
    let s = spec(
        "opus",
        "exact",
        "  - { label: h, agent: { harness: claude-code }, model: opus }\n",
    );
    let e = find(&s, "h", "--target").expect_err("agent").to_string();
    assert!(e.contains("`agent` target"), "{e}");
}

/// The words a reader acts on: trials per side, the warning about small counts, and partial.
#[test]
fn the_text_states_the_trials_and_says_small_counts_are_unstable() {
    let text = rows("mid", "target", 3, 8)
        + &rows("mid", "reference", 8, 8)
        + &rows("short", "target", 0, 6)
        + &rows("short", "reference", 1, 8);
    let band = FairnessBand::default();
    let m = super::Measured {
        trials: recorded::count(&text, &[]).expect("counts"),
        source: serde_json::json!({ "from_trials": "t.jsonl" }),
        warnings: vec![],
        run: None,
    };
    let rows = assess(&band, &m.trials).expect("assessed");
    let out = report::text(&band, &m, &rows);
    for needle in [
        "trials per side: 8; fair is 1-5 target passes and at least 6 reference passes",
        "3/8 (9-76%)",
        "8/8 (63-100%)",
        "Small counts are unstable",
        "6 of 8 target and 8 of 8 reference trials finished",
        "2 case(s): 1 fair, 0 too_easy, 0 out_of_reach, 0 suspect, 1 unmeasured",
        "PARTIAL",
        "no case was changed, dropped or graded",
    ] {
        assert!(out.contains(needle), "wanted `{needle}` in:\n{out}");
    }
    assert_eq!(exit_code(&rows), 4);
    assert_eq!(exit_code(&rows[..1]), 0);
    let v = report::json(&band, &m, &rows).expect("json");
    assert_eq!(
        (&v["status"], &v["band"]["trials"]),
        (&"partial".into(), &8.into())
    );
    assert!(!v.to_string().contains("difficulty"));
}

#[test]
fn the_verb_parses_with_its_defaults_and_refuses_half_a_request() {
    let head = ["lt-runner", "spec", "fairness"];
    let parse = |rest: &[&str]| Cli::try_parse_from(head.iter().chain(rest));
    let live = ["--spec", "s.yml", "--target", "a", "--reference", "b"];
    let cli = parse(&live).expect("a live run");
    assert!(matches!(
        &cli.cmd,
        Cmd::Spec {
            action: SpecCmd::Fairness {
                trials: 8,
                target_band: (1, 5),
                reference_min: 6,
                plan: false,
                from_trials: None,
                ..
            }
        }
    ));
    assert!(parse(&["--from-trials", "t.jsonl", "--case", "a", "--case", "b"]).is_ok());
    for bad in [
        &live[..4],
        &[][..],
        &["--from-trials", "t.jsonl", "--target", "a"],
        &["--from-trials", "t.jsonl", "--plan"],
        &["--from-trials", "t.jsonl", "--trials", "0"],
        &["--from-trials", "t.jsonl", "--target-band", "five"],
    ] {
        assert!(parse(bad).is_err(), "{bad:?} parsed");
    }
}
