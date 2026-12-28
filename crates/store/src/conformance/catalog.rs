//! The definition catalog every backend must carry: prices, benchmarks, datasets, rubrics.

use lighttrack_core::time::Timestamp;
use serde_json::json;

use lighttrack_core::{
    new_id, Benchmark, BenchmarkCase, BenchmarkRun, Dataset, DatasetItem, Difficulty,
    DimensionCheck, DimensionKind, ModelPriceRow, Rubric, RubricDimension,
};

use crate::Scope;
use crate::{Result, Store};

pub(super) fn prices(store: &dyn Store) -> Result<()> {
    let model = format!("conf-{}", new_id());
    let mut row = ModelPriceRow {
        provider: "conformance".into(),
        model: model.clone(),
        input_per_mtok: 1.0,
        output_per_mtok: 2.0,
        cached_input_per_mtok: Some(0.1),
        effective_from: Timestamp::now(),
        verified_at: None,
        note: None,
        source_url: None,
    };
    store.upsert_price(&row)?;
    let found = store
        .list_prices()?
        .into_iter()
        .find(|p| p.provider == "conformance" && p.model == model)
        .expect("upserted price present");
    assert!((found.input_per_mtok - 1.0).abs() < 1e-9);

    // Conflict path: a second upsert on the same (provider, model, effective_from) corrects that
    // one point on the timeline in place. Adding a *later* row instead appends — see
    // `conformance::pricing`, which is where the dated-book semantics are pinned.
    row.output_per_mtok = 9.0;
    store.upsert_price(&row)?;
    let updated = store
        .list_prices()?
        .into_iter()
        .find(|p| p.model == model)
        .expect("price still present");
    assert!(
        (updated.output_per_mtok - 9.0).abs() < 1e-9,
        "upsert ON CONFLICT updates"
    );
    Ok(())
}

pub(super) fn benchmarks(store: &dyn Store, pid: &str) -> Result<()> {
    let target = json!([{ "provider": "anthropic", "model": "haiku" }]);
    let b = Benchmark {
        id: new_id(),
        project_id: pid.into(),
        name: "bench".into(),
        rubric: "is it right".into(),
        judge_model: "haiku".into(),
        target: target.clone(),
        dataset_ref: None,
        rubric_id: None,
        dataset: vec![
            BenchmarkCase {
                holdout: false,
                input: "2+2".into(),
                expected: Some("4".into()),
                output: Some("4".into()),
                difficulty: Some(Difficulty::Easy),
                // Track residue (M32): the mined-case keys ride in the same blob; a backend that
                // drops one loses the name a proposal and a run report call the case by.
                id: Some("sum".into()),
                source_event_id: Some("ev-source".into()),
                tier: Some(lighttrack_core::CaseClass::Hard),
                git_ref: Some("v1.2.0".into()),
                env: Some([("FIXTURE".to_string(), "small".to_string())].into()),
            },
            // Ungraded, beside a graded one: `benchmarks.dataset` is stored as one JSON blob, so
            // the way this regresses is a serializer that fills the absent tier in.
            BenchmarkCase {
                id: None,
                holdout: false,
                input: "prove it".into(),
                expected: None,
                output: Some("no".into()),
                difficulty: None,
                ..Default::default()
            },
        ],
        baseline_score: Some(0.8),
        use_case: None,
        created_at: Timestamp::now(),
    };
    store.create_benchmark(&b)?;
    let got = store
        .get_benchmark(Scope::Operator, &b.id)?
        .expect("get_benchmark Some");
    assert_eq!(got.name, "bench");
    assert_eq!(got.dataset.len(), 2);
    assert_eq!(got.target, target, "benchmark target round-trip");
    assert_eq!(
        got.dataset[0].difficulty,
        Some(Difficulty::Easy),
        "a case's graded tier must survive the round trip"
    );
    assert_eq!(
        got.dataset[1].difficulty, None,
        "an ungraded case must read back UNGRADED, never as a middle tier"
    );
    assert_eq!(
        json!(got.dataset),
        json!(b.dataset),
        "every case key (id, source_event_id, tier, ref, env) must survive the round trip"
    );
    assert!(store.list_benchmarks(pid)?.iter().any(|x| x.id == b.id));

    let run = BenchmarkRun {
        id: new_id(),
        benchmark_id: b.id.clone(),
        started_at: Timestamp::now(),
        finished_at: Some(Timestamp::now()),
        n_cases: 1,
        mean_score: Some(1.0),
        pass_rate: Some(1.0),
        cost_usd: 0.005,
        status: "passed".into(),
        p50_latency_ms: Some(100),
        p95_latency_ms: Some(200),
        total_tokens: Some(123),
        report: json!({ "note": "ok" }),
    };
    store.create_benchmark_run(&run)?;
    let runs = store.list_benchmark_runs(Scope::Operator, &b.id)?;
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].n_cases, 1);
    assert_eq!(runs[0].total_tokens, Some(123));
    assert_eq!(
        runs[0].report,
        json!({ "note": "ok" }),
        "run report round-trip"
    );

    // Two runs sharing a start instant must both be listed. `benchmark_runs` has no insertion
    // column, so `started_at` alone cannot order them — how each backend BREAKS that tie is a
    // per-backend contract pinned where that backend's SQL lives (`sqlite::benchmarks`), because
    // the tie-break is `id DESC` on the SQL backends and Firestore's single-key ordering cannot
    // offer it. What every backend owes here is only that a tie loses neither row.
    let tied_at = run.started_at;
    for _ in 0..2 {
        store.create_benchmark_run(&BenchmarkRun {
            id: new_id(),
            started_at: tied_at,
            ..run.clone()
        })?;
    }
    let runs = store.list_benchmark_runs(Scope::Operator, &b.id)?;
    assert_eq!(runs.len(), 3, "a started_at tie drops no run");
    Ok(())
}

pub(super) fn datasets(store: &dyn Store, pid: &str) -> Result<()> {
    let d = Dataset {
        id: new_id(),
        project_id: pid.into(),
        name: "ds".into(),
        version: 1,
        frozen: false,
        source: Some("conf".into()),
        created_at: Timestamp::now(),
        parent_id: None,
    };
    store.create_dataset(&d)?;
    assert!(store.get_dataset(Scope::Operator, &d.id)?.is_some());
    assert!(store
        .list_datasets(pid.into())?
        .iter()
        .any(|x| x.id == d.id));

    let item = DatasetItem {
        id: new_id(),
        dataset_id: d.id.clone(),
        input: "2+2".into(),
        output: None,
        expected: Some("4".into()),
        context: None,
        tags: vec!["t".into()],
        source_event_id: None,
        anonymization: json!({ "method": "regex", "redactions": 0 }),
        input_hash: None,
        difficulty: Some(Difficulty::Hard),
    };
    store.create_dataset_item(&item)?;
    // The ungraded twin. It is written in the same breath as the graded one because the failure
    // worth catching is not "the tier does not persist" — it is a backend that persists a tier and
    // reads an absent one back as the middle rung, which no single-item test can see.
    let ungraded = DatasetItem {
        id: new_id(),
        input: "1+1".into(),
        difficulty: None,
        ..item.clone()
    };
    store.create_dataset_item(&ungraded)?;

    let items = store.list_dataset_items(Scope::Operator, &d.id)?;
    assert_eq!(items.len(), 2);
    let graded = items.iter().find(|i| i.id == item.id).expect("graded item");
    assert_eq!(graded.expected, Some("4".to_string()));
    assert_eq!(
        graded.anonymization,
        json!({ "method": "regex", "redactions": 0 })
    );
    assert_eq!(
        graded.difficulty,
        Some(Difficulty::Hard),
        "the graded tier must survive the round trip"
    );
    let back = items
        .iter()
        .find(|i| i.id == ungraded.id)
        .expect("ungraded item");
    assert_eq!(
        back.difficulty, None,
        "an ungraded case must read back UNGRADED, never as a middle tier"
    );

    store.set_dataset_frozen(Scope::Operator, &d.id, true)?;
    assert!(
        store
            .get_dataset(Scope::Operator, &d.id)?
            .expect("dataset")
            .frozen,
        "frozen after set"
    );
    Ok(())
}

pub(super) fn rubrics(store: &dyn Store, pid: &str) -> Result<()> {
    let r = Rubric {
        id: new_id(),
        project_id: pid.into(),
        name: "rub".into(),
        version: 1,
        supersedes: None,
        dimensions: vec![
            RubricDimension {
                key: "correct".into(),
                description: "is it right".into(),
                weight: 1.0,
                anchors: vec!["1.0 = yes".into()],
                floor: Some(0.5),
                kind: DimensionKind::Llm,
                check: DimensionCheck::default(),
                allow_na: false,
                // worst_case must survive the round trip too, or a reloaded rubric would let
                // the judge average a single failing turn away.
                worst_case: true,
            },
            // An N/A-able judged dimension: the flag must survive the round trip, or a reloaded
            // rubric would force the judge to score what it was allowed to call not applicable.
            RubricDimension {
                key: "recovery".into(),
                description: "recovers from a mistake".into(),
                weight: 1.0,
                anchors: vec![],
                floor: None,
                kind: DimensionKind::Llm,
                check: DimensionCheck::default(),
                allow_na: true,
                worst_case: false,
            },
            // A deterministic dimension: its kind + config must survive the round-trip on every
            // backend, or a mixed rubric would silently degrade to all-LLM after a reload.
            RubricDimension {
                key: "answer".into(),
                description: "exact answer".into(),
                weight: 2.0,
                anchors: vec![],
                floor: Some(1.0),
                kind: DimensionKind::Numeric,
                check: DimensionCheck {
                    expect: Some("42".into()),
                    tolerance: Some(0.1),
                    ..Default::default()
                },
                allow_na: false,
                worst_case: false,
            },
        ],
        threshold: 0.7,
        created_at: Timestamp::now(),
        context: None,
        hide_expected: false,
    };
    store.create_rubric(&r)?;
    let got = store
        .get_rubric(Scope::Operator, &r.id)?
        .expect("get_rubric Some");
    assert_eq!(got.dimensions.len(), 3);
    assert_eq!(got.dimensions[0].key, "correct");
    assert_eq!(got.dimensions[0].floor, Some(0.5));
    assert_eq!(got.dimensions[0].kind, DimensionKind::Llm);
    assert!(!got.dimensions[0].allow_na);
    assert!(got.dimensions[1].allow_na, "allow_na round-trips");
    assert_eq!(got.dimensions[2].kind, DimensionKind::Numeric);
    assert_eq!(got.dimensions[2].check.expect.as_deref(), Some("42"));
    assert_eq!(got.dimensions[2].check.tolerance, Some(0.1));
    assert!(store.list_rubrics(pid)?.iter().any(|x| x.id == r.id));
    Ok(())
}
