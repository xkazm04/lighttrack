//! A plan is read-only and its floor is the verdict's own arithmetic: both are pinned here.

use std::sync::Arc;

use clap::Parser;
use serde_json::{json, Value};

use lighttrack_core::{BenchTarget, BenchmarkRun, ModelPriceRow};
use lighttrack_engine::Routing;

use super::render::text;
use super::{build, gather, run, Definition, Floor};
use crate::bench_cmd::BenchArgs;
use crate::cli::Cli;
use crate::compare::stub::{serve_logged, Posts, Requests};

/// Every API billed, whatever the machine running the tests has in its environment.
const KEYED: Routing = Routing {
    anthropic_api_key: true,
    bare: false,
};

fn target(label: &str) -> BenchTarget {
    serde_json::from_value(json!({ "provider": "openai", "model": "m", "label": label }))
        .expect("target")
}

fn price(provider: &str, model: &str) -> ModelPriceRow {
    serde_json::from_value(json!({
        "provider": provider, "model": model,
        "input_per_mtok": 1_000.0, "output_per_mtok": 1_000.0,
    }))
    .expect("price")
}

fn definition(labels: &[&str], n_cases: usize) -> Definition {
    Definition {
        name: "triage".into(),
        judge: "anthropic/j".into(),
        rubric_id: Some("r1".into()),
        model_judged: true,
        targets: labels.iter().map(|l| target(l)).collect(),
        n_cases,
        history_from: "benchmark b".into(),
    }
}

/// A finished compare run of `label` over cases `1..=n`, with `extra` merged into its report.
fn finished(id: &str, label: &str, n: u32, extra: Value) -> BenchmarkRun {
    let cases: Vec<Value> = (1..=n)
        .map(|c| json!({ "case": c, "score": 1.0 }))
        .collect();
    let mut report = json!({
        "mode": "compare", "target": label, "cases": cases,
        "judge": "anthropic/j", "rubric_id": "r1",
    });
    for (k, v) in extra.as_object().expect("object") {
        report[k] = v.clone();
    }
    serde_json::from_value(json!({
        "id": id, "benchmark_id": "b", "started_at": "2026-12-01T00:00:00Z",
        "finished_at": "2026-12-01T00:01:00Z", "n_cases": n, "cost_usd": 0.0,
        "status": "passed", "report": report,
    }))
    .expect("run")
}

fn paired(sd: f64) -> Value {
    json!({ "significance": { "power": { "sd_paired": sd } } })
}

/// The scope's golden, read forward: the fixture's spread (sd 0.2262) over 36 cases at α 0.05
/// detects 10.56 pts, and 161 cases would detect 5.
#[test]
fn the_floor_is_predicted_from_the_spread_of_the_run_it_would_pair_against() {
    let history = [finished("run-aaaaaaaa", "haiku", 36, paired(0.2262))];
    let plan = build(
        KEYED,
        &definition(&["haiku"], 36),
        &[],
        &history,
        (1, 1),
        25.0,
    );
    let Floor::Predicted { power, from_run } = &plan.rows[0].floor else {
        panic!(
            "a paired baseline predicts a floor: {:?}",
            plan.rows[0].floor
        );
    };
    assert_eq!(from_run, "run-aaaaaaaa");
    assert!((power.detectable_drop - 0.1056).abs() < 1e-4, "{power:?}");
    assert_eq!(power.cases_for["0.05"], 161);
    assert_eq!(power.paired_cases, 36);
    let out = text(&plan);
    assert!(
        out.contains("10.6 pts; 161 cases would detect 5 pts"),
        "{out}"
    );
}

/// Twice the cases is not half the floor, and more targets cost power: the plan carries the
/// planned case count and the corrected α, not the previous run's.
#[test]
fn the_floor_moves_with_the_planned_cases_and_the_number_of_targets() {
    let history = [
        finished("a", "haiku", 36, paired(0.226)),
        finished("b", "opus", 36, paired(0.226)),
    ];
    let drop = |labels: &[&str], n: usize| {
        let plan = build(KEYED, &definition(labels, n), &[], &history, (1, 1), 0.0);
        match &plan.rows[0].floor {
            Floor::Predicted { power, .. } => power.detectable_drop,
            other => panic!("{other:?}"),
        }
    };
    let one = drop(&["haiku"], 36);
    assert!((drop(&["haiku"], 144) - one / 2.0).abs() < 1e-3);
    assert!(
        drop(&["haiku", "opus"], 36) > one,
        "two targets test each at alpha/2"
    );
}

#[test]
fn a_target_with_no_paired_history_gets_no_invented_floor() {
    let history = [
        // A first run: finished, comparable, and never paired against anything.
        finished("first", "sonnet", 36, json!({})),
        // Scored by another judge: not a baseline, exactly as the verdict would rule.
        finished(
            "other",
            "opus",
            36,
            json!({ "judge": "openai/gpt", "significance": { "power": { "sd_paired": 0.2 } } }),
        ),
    ];
    let plan = build(
        KEYED,
        &definition(&["sonnet", "opus", "new"], 36),
        &[],
        &history,
        (1, 1),
        25.0,
    );
    assert_eq!(
        plan.rows[0].floor,
        Floor::FirstPair {
            from_run: "first".into()
        }
    );
    assert_eq!(plan.rows[1].floor, Floor::NoBaseline);
    assert_eq!(plan.rows[2].floor, Floor::NoBaseline);
    let out = text(&plan);
    assert!(out.contains("recorded no paired spread"), "{out}");
    assert!(out.contains("the verdict would be no_baseline"), "{out}");
}

#[test]
fn the_plan_counts_calls_per_target_and_says_when_the_run_would_be_refused() {
    let prices = [price("openai", "m"), price("anthropic", "j")];
    // $1000/Mtok: a generation is $1.5 and a judge call $1.9, so 10 cases x 2 samples = $68.
    let plan = build(
        KEYED,
        &definition(&["a", "b"], 10),
        &prices,
        &[],
        (2, 1),
        100.0,
    );
    assert_eq!(plan.rows.len(), 2);
    assert_eq!(
        (plan.rows[0].cost.gen_calls, plan.rows[0].cost.judge_calls),
        (20, 20)
    );
    assert!((plan.rows[0].cost.usd - 68.0).abs() < 1e-9);
    assert!((plan.total.usd - 136.0).abs() < 1e-9);
    let out = text(&plan);
    assert!(out.contains("the run would be refused"), "{out}");
    let roomy = build(
        KEYED,
        &definition(&["a", "b"], 10),
        &prices,
        &[],
        (2, 1),
        500.0,
    );
    assert!(text(&roomy).contains("the paid estimate is within it"));
    // A mechanical rubric makes no judge call, and the plan does not count one.
    let mechanical = Definition {
        model_judged: false,
        ..definition(&["a"], 10)
    };
    let plan = build(KEYED, &mechanical, &prices, &[], (1, 1), 0.0);
    assert_eq!(plan.rows[0].cost.judge_calls, 0);
    assert!(text(&plan).contains("no judge model"));
}

/// A seat target is planned in its own column: its list price is shown, the paid total and the
/// `--max-cost` line ignore it.
#[test]
fn a_seat_target_is_planned_in_its_own_column() {
    let prices = [
        price("codex", "gpt-x"),
        price("openai", "m"),
        price("anthropic", "j"),
    ];
    let seat: BenchTarget =
        serde_json::from_value(json!({ "provider": "codex", "model": "gpt-x", "label": "seat" }))
            .expect("target");
    let def = Definition {
        targets: vec![seat, target("paid")],
        model_judged: false,
        ..definition(&[], 10)
    };
    // $1.5 a generation: 10 on the seat, 10 billed.
    let plan = build(KEYED, &def, &prices, &[], (1, 1), 20.0);
    assert_eq!(plan.rows[0].cost.seat_calls, 10);
    assert_eq!(plan.rows[0].cost.usd, 0.0);
    assert!((plan.total.usd - 15.0).abs() < 1e-9);
    assert!((plan.total.seat_usd - 15.0).abs() < 1e-9);
    let out = text(&plan);
    let row = |label: &str| {
        out.lines()
            .find(|l| l.trim_start().starts_with(label))
            .unwrap_or_else(|| panic!("a row for {label}: {out}"))
            .to_string()
    };
    assert!(row("seat").contains("~$0.00") && row("seat").contains("10 call(s) ~$15.00"));
    assert!(
        row("paid").contains("~$15.00") && row("paid").contains(" - "),
        "{out}"
    );
    assert!(
        out.contains("the paid estimate is within it"),
        "$30 at list price, $15 billed, ceiling $20: {out}"
    );
    assert!(out.contains("do not count against --max-cost"), "{out}");
}

const SPEC: &str = r#"
name: offline-plan
judge: openai/judge-x
rubric:
  threshold: 0.8
  dimensions: [ { key: hit, kind: llm, weight: 1, description: "is it right" } ]
targets:
  - label: strong
    http: BASE/t/strong
  - label: weak
    http: BASE/t/weak
cases:
  - { input: "easy a", expected: ok }
  - { input: "hard a", expected: ok }
  - { input: "hard b", expected: ok }
"#;

/// Acceptance: against the stub that plays the API, the targets and the judge, a plan prints a
/// row per target and the stub sees GETs only. No target, no judge, no upsert, no run.
#[test]
fn a_plan_prints_a_row_per_target_and_calls_nothing() {
    let (posts, log): (Posts, Requests) = (Arc::default(), Arc::default());
    let base = serve_logged(posts.clone(), log.clone());
    let dir = std::env::temp_dir().join(format!("lt-plan-{}", lighttrack_core::new_id()));
    std::fs::create_dir_all(&dir).expect("scratch dir");
    let file = dir.join("spec.yml");
    std::fs::write(&file, SPEC.replace("BASE", &base)).expect("spec file");
    let path = file.to_string_lossy().to_string();

    let cli = Cli::parse_from(["lt-runner", "--base", &base, "serve"]);
    let http = crate::http::client().expect("client");
    let args = BenchArgs {
        benchmark: None,
        spec: Some(&path),
        samples: 1,
        gen_samples: 1,
        batch: 1,
        heal: false,
        gate: false,
        pairwise: false,
        baseline: None,
        write_baseline: None,
        report: None,
        report_md: None,
        project: None,
        store_answers: true,
        cases: None,
    };
    let (def, history) = gather(&cli, &http, &args).expect("gather");
    assert!(history.is_empty());
    let prices: Vec<ModelPriceRow> = crate::bench::fetch_prices(&cli, &http);
    let out = text(&build(KEYED, &def, &prices, &history, (1, 1), cli.max_cost));
    for label in ["strong", "weak"] {
        let row = out
            .lines()
            .find(|l| l.trim_start().starts_with(label))
            .unwrap_or_else(|| panic!("a row for {label}: {out}"));
        let cols: Vec<&str> = row.split_whitespace().collect();
        assert_eq!(
            &cols[1..3],
            ["3", "3"],
            "3 generations, 3 judge calls: {row}"
        );
    }
    assert!(out.contains("judge openai/judge-x"), "{out}");
    assert!(out.contains("this spec is not stored yet"), "{out}");
    assert_eq!(run(&cli, &http, &args).expect("plan"), 0);

    let seen = log.lock().unwrap().clone();
    assert!(!seen.is_empty(), "the plan did read the API");
    assert!(
        seen.iter().all(|(m, _)| m == "GET"),
        "a plan makes no call and writes nothing: {seen:?}"
    );
    assert!(posts.lock().unwrap().is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

/// A fresh API has no history, and `bench --baseline` would seed it from the file: the plan reads
/// the same file rather than predicting from nothing, and posts none of it.
#[test]
fn a_plan_reads_the_baseline_file_a_run_would_seed() {
    let (posts, log): (Posts, Requests) = (Arc::default(), Arc::default());
    let base = serve_logged(posts.clone(), log.clone());
    let dir = std::env::temp_dir().join(format!("lt-plan-{}", lighttrack_core::new_id()));
    std::fs::create_dir_all(&dir).expect("scratch dir");
    let (spec_file, baseline) = (dir.join("spec.yml"), dir.join("baseline.json"));
    std::fs::write(&spec_file, SPEC.replace("BASE", &base)).expect("spec file");
    let spec_path = spec_file.to_string_lossy().to_string();
    let baseline_path = baseline.to_string_lossy().to_string();

    let cli = Cli::parse_from(["lt-runner", "--base", &base, "serve"]);
    let http = crate::http::client().expect("client");
    let digest =
        crate::spec::spec_digest(&crate::spec::load(&spec_path).expect("spec"), &cli.model);
    let mut scored = paired(0.1);
    scored["judge"] = json!("openai/judge-x");
    let seeded = finished("seeded-run-1", "strong", 3, scored);
    crate::spec::write_baseline(&baseline_path, &digest, &[json!(seeded)]).expect("baseline");

    let args = BenchArgs {
        benchmark: None,
        spec: Some(&spec_path),
        samples: 1,
        gen_samples: 1,
        batch: 1,
        heal: false,
        gate: false,
        pairwise: false,
        baseline: Some(&baseline_path),
        write_baseline: None,
        report: None,
        report_md: None,
        project: None,
        store_answers: true,
        cases: None,
    };
    let (def, history) = gather(&cli, &http, &args).expect("gather");
    assert!(
        def.history_from.starts_with("baseline file"),
        "{}",
        def.history_from
    );
    let plan = build(KEYED, &def, &[], &history, (1, 1), 0.0);
    assert!(
        matches!(&plan.rows[0].floor, Floor::Predicted { from_run, .. } if from_run == "seeded-run-1"),
        "{:?}",
        plan.rows[0].floor
    );
    assert_eq!(plan.rows[1].floor, Floor::NoBaseline);
    assert!(log.lock().unwrap().iter().all(|(m, _)| m == "GET"));
    assert!(posts.lock().unwrap().is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}
