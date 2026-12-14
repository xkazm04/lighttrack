use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use lighttrack_core::{Benchmark, BenchmarkRun, Rubric, TargetKind};

use super::baseline::{read_file, reseat, SeedOutcome};
use super::parse::{from_str, load};
use super::upsert::definition_matches;
use super::{spec_digest, ResolvedSpec};
use crate::history::{previous_case_scores, Comparable, Instrument};
use crate::stats::CaseScore;

const INLINE: &str = r#"
name: support-replies
rubric:
  threshold: 0.8
  dimensions: [ { key: ok, kind: exact, weight: 1, check: { path: /answer } } ]
targets:
  - label: haiku
    provider: anthropic
    model: claude-haiku-4-5
    effort: low
    system_prompt: "Answer as JSON."
  - label: my-service
    http: https://svc.example.com/answer
cases:
  - { input: "2+2?", expected: 4 }
  - { input: "3+3?", expected: "6" }
"#;

fn scratch() -> PathBuf {
    let d = std::env::temp_dir().join(format!("lt-spec-{}", lighttrack_core::new_id()));
    std::fs::create_dir_all(d.join("prompts")).expect("scratch dir");
    d
}

fn inline() -> ResolvedSpec {
    from_str(INLINE, Path::new(".")).expect("inline spec parses")
}

#[test]
fn an_inline_spec_resolves_onto_the_api_types() {
    let s = inline();
    assert_eq!(s.name, "support-replies");
    assert_eq!(s.project, "ci", "the default project");
    assert_eq!(s.rubric.threshold, 0.8);
    assert_eq!(
        s.rubric.dimensions[0].description, "ok",
        "the key stands in"
    );
    assert!(!s.model_judged(), "an exact check is not judged");
    assert_eq!(
        s.cases[0].expected.as_deref(),
        Some("4"),
        "YAML's 4 is the text 4"
    );
    let haiku = &s.targets[0];
    assert_eq!(
        (haiku.provider.as_str(), haiku.model.as_str()),
        ("anthropic", "claude-haiku-4-5")
    );
    assert_eq!(haiku.system_prompt.as_deref(), Some("Answer as JSON."));
    assert!(haiku.effort.is_some());
}

#[test]
fn an_http_target_maps_to_an_endpoint_named_by_its_label() {
    let svc = &inline().targets[1];
    assert_eq!(svc.provider, "http");
    assert_eq!(svc.model, "my-service");
    assert_eq!(svc.display_label(), "my-service");
    assert_eq!(
        svc.kind,
        TargetKind::Http {
            url: "https://svc.example.com/answer".into()
        }
    );
    let mixed = INLINE.replace("http: https", "provider: x\n    http: https");
    let e = format!("{:#}", from_str(&mixed, Path::new(".")).unwrap_err());
    assert!(e.contains("`provider`") && e.contains("http"), "{e}");
}

#[test]
fn unknown_keys_are_refused_by_name() {
    for (typo, key) in [
        (INLINE.replace("targets:", "targts:"), "targts"),
        (INLINE.replace("model: claude", "modle: claude"), "modle"),
        (
            INLINE.replace("{ input: \"3+3?\"", "{ inptu: \"3+3?\""),
            "inptu",
        ),
        (INLINE.replace("weight: 1", "wieght: 1"), "wieght"),
    ] {
        let e = format!("{:#}", from_str(&typo, Path::new(".")).unwrap_err());
        assert!(e.contains(&format!("`{key}`")), "{key}: {e}");
    }
}

#[test]
fn file_variants_resolve_relative_to_the_spec_not_the_cwd() {
    let d = scratch();
    std::fs::write(d.join("prompts/support.md"), "Answer as JSON.").unwrap();
    std::fs::write(d.join("schema.json"), r#"{"type":"object"}"#).unwrap();
    std::fs::write(
        d.join("rubric.json"),
        r#"{"threshold":0.8,"dimensions":[{"key":"ok","kind":"exact","weight":1,"check":{"path":"/answer"}}]}"#,
    )
    .unwrap();
    std::fs::write(
        d.join("cases.jsonl"),
        "{\"input\":\"2+2?\",\"expected\":\"4\"}\n\n{\"input\":\"3+3?\",\"expected\":\"6\"}\n",
    )
    .unwrap();
    let spec = "name: support-replies\nrubric_file: rubric.json\ncases_file: cases.jsonl\n\
                targets:\n  - label: haiku\n    provider: anthropic\n    model: claude-haiku-4-5\n    \
                effort: low\n    system_prompt_file: prompts/support.md\n    schema_file: schema.json\n  \
                - label: my-service\n    http: https://svc.example.com/answer\n";
    std::fs::write(d.join("spec.yml"), spec).unwrap();
    let s = load(d.join("spec.yml").to_str().unwrap()).expect("file spec loads");
    assert_eq!(
        s.targets[0].system_prompt.as_deref(),
        Some("Answer as JSON.")
    );
    assert_eq!(s.targets[0].schema, Some(json!({"type":"object"})));
    assert_eq!(s.cases.len(), 2);
    assert_eq!(s.cases[0].expected.as_deref(), Some("4"));
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn either_form_of_a_part_but_not_both() {
    let both = INLINE.replace("rubric:\n", "rubric_file: r.json\nrubric:\n");
    let e = format!("{:#}", from_str(&both, Path::new(".")).unwrap_err());
    assert!(e.contains("exclusive"), "{e}");
}

#[test]
fn the_digest_is_what_is_measured_not_how_it_was_written() {
    let d = scratch();
    std::fs::write(d.join("p.md"), "Answer as JSON.").unwrap();
    let via_file = INLINE.replace(
        "system_prompt: \"Answer as JSON.\"",
        "system_prompt_file: p.md",
    );
    let a = spec_digest(&inline(), "opus");
    let b = spec_digest(&from_str(&via_file, &d).unwrap(), "opus");
    assert_eq!(
        a, b,
        "a prompt by path and the same text inline are one spec"
    );
    assert_eq!(a.len(), 64);
    assert_eq!(
        a,
        spec_digest(&inline(), "haiku"),
        "no judge decides a deterministic rubric"
    );
    let moved = INLINE.replace("3+3?", "3+4?");
    assert_ne!(
        a,
        spec_digest(&from_str(&moved, Path::new(".")).unwrap(), "opus")
    );
    let judged = INLINE.replace("kind: exact, ", "");
    let j = from_str(&judged, Path::new(".")).unwrap();
    assert_ne!(
        spec_digest(&j, "opus"),
        spec_digest(&j, "haiku"),
        "an llm rubric's judge is part of it"
    );
    let _ = std::fs::remove_dir_all(&d);
}

fn stored(s: &ResolvedSpec) -> (Benchmark, Rubric) {
    let rubric: Rubric = serde_json::from_value(json!({
        "id": "r1", "name": "x", "threshold": s.rubric.threshold, "dimensions": s.rubric.dimensions,
    }))
    .unwrap();
    let bench: Benchmark = serde_json::from_value(json!({
        "id": "b1", "name": s.name, "rubric": "", "judge_model": "opus@xhigh",
        "target": s.targets, "dataset": s.cases, "rubric_id": "r1",
    }))
    .unwrap();
    (bench, rubric)
}

#[test]
fn a_stored_benchmark_is_reused_only_when_its_definition_is_the_specs() {
    let s = inline();
    let (b, r) = stored(&s);
    assert!(definition_matches(&b, Some(&r), &s, "anything"));
    let mut moved = s.clone();
    moved.baseline_score = Some(0.5);
    assert!(!definition_matches(&b, Some(&r), &moved, "opus@xhigh"));
    let mut fewer = s.clone();
    fewer.cases.pop();
    assert!(!definition_matches(&b, Some(&r), &fewer, "opus@xhigh"));
    assert!(
        !definition_matches(&b, None, &s, "opus@xhigh"),
        "an unreadable rubric is not a match"
    );
}

fn baseline_run(target: &str) -> Value {
    json!({
        "id": "old-run", "benchmark_id": "old-bench", "started_at": "2026-12-01T00:00:00.000000000Z",
        "finished_at": "2026-12-01T00:01:00.000000000Z", "n_cases": 2, "cost_usd": 0.0,
        "status": "no_baseline",
        "report": { "mode": "compare", "target": target, "rubric_id": "old-rubric",
                    "cases": [ { "case": 1, "score": 1.0 }, { "case": 2, "score": 1.0 } ] },
    })
}

/// The acceptance property: a seeded run is found by the same rule that finds a native one, so the
/// next run's verdict is a PAIRED test against it.
#[test]
fn a_seeded_baseline_is_the_previous_comparable_run_history_pairs_against() {
    let seeded = reseat(&baseline_run("my-service"), "new-bench", Some("new-rubric"));
    assert_ne!(
        seeded["id"],
        json!("old-run"),
        "a fresh id: the old one names a row elsewhere"
    );
    assert_eq!(seeded["benchmark_id"], json!("new-bench"));
    assert_eq!(seeded["report"]["rubric_id"], json!("new-rubric"));
    assert_eq!(
        seeded["report"]["baseline_seed"]["run_id"],
        json!("old-run")
    );
    let run: BenchmarkRun = serde_json::from_value(seeded).expect("posts as a BenchmarkRun");
    // A spec benchmark has an inline dataset, so neither run records a dataset version.
    let current = [CaseScore::new(1, 0.0), CaseScore::new(2, 1.0)];
    let any = Instrument::default();
    let as_target = |target| Comparable {
        target,
        current: &current,
        dsv: None,
        instrument: &any,
    };
    let prev = previous_case_scores(std::slice::from_ref(&run), &as_target("my-service"))
        .expect("the seeded run pairs");
    assert_eq!(
        prev.scores,
        vec![CaseScore::new(1, 1.0), CaseScore::new(2, 1.0)]
    );
    assert!(
        previous_case_scores(&[run], &as_target("haiku")).is_none(),
        "per target"
    );
}

/// Missing stays a plain "no comparable run"; anything else that keeps a named baseline from being
/// used is a reason to force the decision to unverified, and says which.
#[test]
fn a_baseline_file_is_classified_before_anything_is_seeded() {
    let d = scratch();
    let f = |n: &str| d.join(n).to_str().unwrap().to_string();
    assert_eq!(
        read_file(&f("nope.json"), "abc").unwrap_err(),
        SeedOutcome::Missing
    );
    std::fs::write(d.join("junk.json"), "not json").unwrap();
    assert!(matches!(
        read_file(&f("junk.json"), "abc"),
        Err(SeedOutcome::Unreadable(_))
    ));
    std::fs::write(
        d.join("other.json"),
        r#"{"schema":"something/9","runs":[]}"#,
    )
    .unwrap();
    assert!(matches!(
        read_file(&f("other.json"), "abc"),
        Err(SeedOutcome::Unreadable(_))
    ));
    let good = json!({ "schema": "lighttrack-baseline/1", "spec_digest": "abc", "runs": [baseline_run("svc")] });
    std::fs::write(d.join("b.json"), good.to_string()).unwrap();
    assert_eq!(
        read_file(&f("b.json"), "xyz").unwrap_err(),
        SeedOutcome::DigestMismatch
    );
    assert_eq!(read_file(&f("b.json"), "abc").unwrap().len(), 1);
    assert!(SeedOutcome::Missing.forced_reason("b.json").is_none());
    assert!(SeedOutcome::HistoryExists.forced_reason("b.json").is_none());
    assert!(SeedOutcome::Seeded(1).forced_reason("b.json").is_none());
    for o in [
        SeedOutcome::DigestMismatch,
        SeedOutcome::Unreadable("not JSON".into()),
        SeedOutcome::Refused("HTTP 400".into()),
    ] {
        assert!(
            o.forced_reason("b.json")
                .is_some_and(|r| r.contains("b.json")),
            "{o:?}"
        );
    }
    let _ = std::fs::remove_dir_all(&d);
}
