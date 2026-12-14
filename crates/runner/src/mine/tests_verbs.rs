//! The verbs around a proposal: `explain`'s story of one case, which sources `--from` takes, and
//! how the three subcommands parse.

use clap::Parser;
use serde_json::json;

use super::propose::tests::seeded;
use super::tests_propose::proposal_with_add;
use super::{explain, sources};
use crate::cli::{Cli, Cmd, SpecCmd};

#[test]
fn explain_tells_a_cases_class_record_signal_and_proof() {
    let p = proposal_with_add();
    let mined_id = p.add[0].id.clone();
    let bench: lighttrack_core::Benchmark = serde_json::from_value(json!({
        "id": "bench-1", "project_id": "lab", "name": "triage", "rubric": "",
        "dataset": [
            { "input": "a" }, { "input": "b" }, { "input": "c" }, { "input": "d" },
            { "input": "e", "id": mined_id, "tier": "hard", "source_event_id": "e1" },
            { "input": "f" },
        ],
    }))
    .expect("benchmark");
    let stats = seeded();
    let mined = explain::story(&bench, &stats, Some(&p), &mined_id).expect("by id");
    assert!(
        mined.starts_with(&format!("case 5 `{mined_id}` of benchmark 'triage'")),
        "{mined}"
    );
    assert!(mined.contains("tier when mined: hard"), "{mined}");
    assert!(mined.contains("class: saturated over 2 run(s)"), "{mined}");
    assert!(
        mined.contains("judge check") && mined.contains("outcome:github-labels@v1"),
        "{mined}"
    );
    assert!(mined.contains("a: passed 1 of 1"), "{mined}");
    assert!(
        mined.contains("mined: judge_vs_outcome") && mined.contains("policy github-labels@v1"),
        "{mined}"
    );
    assert!(
        mined.contains("proof: the served answer fails it (1 checked) and the reference passes"),
        "{mined}"
    );
    assert!(mined.contains("proposal: keep (judge_check"), "{mined}");

    let authored = explain::story(&bench, &stats, Some(&p), "3").expect("by position");
    assert!(
        authored.contains("class: saturated") && authored.contains("proposal: retire (saturated)"),
        "{authored}"
    );
    assert!(authored.contains("mined: not recorded here"), "{authored}");
    let unjudged = explain::story(&bench, &stats, None, "6").expect("by position");
    assert!(
        unjudged.contains("unclassified (never judged by: b)"),
        "{unjudged}"
    );

    // Proposed and not applied yet: the proposal is all there is to say.
    let pending = explain::story(&bench, &stats, Some(&p), &p.add[1].id).expect("proposed");
    assert!(
        pending.contains("not in it yet") && pending.contains("proof: none"),
        "{pending}"
    );
    let e = explain::story(&bench, &stats, Some(&p), "nope")
        .expect_err("unknown")
        .to_string();
    assert!(e.contains("no case 'nope'"), "{e}");
}

#[test]
fn every_source_is_accepted_and_an_unknown_one_is_named() {
    assert_eq!(sources("stats").expect("stats"), ["stats"]);
    assert_eq!(
        sources(" outcomes , stats,outcomes").expect("list"),
        ["outcomes", "stats"],
        "each once, in the order asked"
    );
    for bad in ["traffic", "stats,labels", "", " , "] {
        let e = sources(bad).expect_err(bad).to_string();
        assert!(e.contains("stats, outcomes, replays, regression"), "{e}");
    }
}

#[test]
fn the_three_verbs_parse_with_their_defaults() {
    let cli = Cli::parse_from(["lt-runner", "spec", "propose", "--benchmark", "b1"]);
    let Cmd::Spec {
        action:
            SpecCmd::Propose {
                benchmark,
                spec,
                runs,
                from,
                threshold,
                out,
                md,
            },
    } = &cli.cmd
    else {
        panic!("expected spec propose");
    };
    assert_eq!(benchmark.as_deref(), Some("b1"));
    assert_eq!(
        (*runs, from.as_str()),
        (5, "stats,outcomes,replays,regression")
    );
    assert!(spec.is_none() && threshold.is_none() && out.is_none() && md.is_none());

    let cli = Cli::parse_from([
        "lt-runner",
        "spec",
        "apply",
        "evals/t.proposal.json",
        "--spec",
        "lighttrack.yml",
        "--inline",
    ]);
    assert!(matches!(
        &cli.cmd,
        Cmd::Spec { action: SpecCmd::Apply { proposal, spec, inline: true } }
            if proposal == "evals/t.proposal.json" && spec == "lighttrack.yml"
    ));
    let cli = Cli::parse_from([
        "lt-runner",
        "spec",
        "explain",
        "mined-0a1b",
        "--benchmark",
        "b1",
    ]);
    assert!(matches!(
        &cli.cmd,
        Cmd::Spec { action: SpecCmd::Explain { case, benchmark, runs: 5, proposal: None } }
            if case == "mined-0a1b" && benchmark == "b1"
    ));
}
