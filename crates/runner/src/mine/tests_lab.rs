//! `spec propose` on Lab #1 (track residue acceptance): the recorded run in `cases/issue-triage/lab1/`
//! — 144 served answers, the judge's verdict on each, and the maintainers' triage as the outcome.
//!
//! What runs for real: the whole `lt-runner spec propose` command over HTTP, then `spec apply` and
//! `bench --spec --gate` on the result. What is a stub: the server. The events and verdicts are
//! built from the recording exactly as the API's Lab fixture posts them, and each derived label
//! is built by core's `derived_label` from core's `score_against_reference` — the two functions
//! the API's derive calls — but the API's derive endpoint itself is not in this test.

use std::collections::{BTreeMap, BTreeSet};

use lighttrack_core::time::Timestamp;
use serde_json::{json, Value};

use lighttrack_core::{derived_label, score_against_reference, CaseClass, OutcomeDecision};

use super::apply::{apply, read_proposal, ApplyArgs};
use super::tests_api::{cli, gate, scratch, spec_text, start, MiniApi};
use super::tests_propose::policy;
use super::{propose, ProposeArgs};

/// Planted in every event's input and in every served answer. The proposal must not contain it.
const SENTINEL: &str = "ZZ-RESIDUE-SENTINEL";
const RUBRIC: &str = "rb-issue-triage";
const DIMENSION: &str = "triage_correct";
/// The four issues no target triaged the way the maintainers did.
const HARD: [&str; 4] = ["134970", "142211", "143373", "143789"];

fn fixture(name: &str) -> Value {
    let path = format!(
        "{}/../../cases/issue-triage/lab1/{name}",
        env!("CARGO_MANIFEST_DIR")
    );
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("{path}: {e}"))
}

fn item_of(event: &str) -> &str {
    event.split('-').nth(1).unwrap_or("")
}

/// Load the recording into the stub. Returns each item's expected triage.
fn seed(api: &MiniApi) -> BTreeMap<String, Value> {
    let (case, rec) = (fixture("case.json"), fixture("recording.json"));
    let policy = policy(Some(DIMENSION));
    let expected: BTreeMap<String, Value> = case["items"]
        .as_array()
        .expect("items")
        .iter()
        .map(|i| {
            (
                i["id"].as_str().expect("id").to_string(),
                i["expected"].clone(),
            )
        })
        .collect();
    let judge = rec["judge"].as_str().expect("judge");
    for r in rec["results"].as_array().expect("results") {
        let (item, target) = (
            r["item"].as_str().expect("item"),
            r["target"].as_str().expect("target"),
        );
        let slug: String = target
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .collect();
        let id = format!("lab-{item}-{slug}");
        // The served answer, with the sentinel inside the model's own sentence.
        let mut answer: Value =
            serde_json::from_str(r["output"].as_str().expect("output")).expect("answer json");
        answer["reason"] = json!(format!(
            "{} {SENTINEL}",
            answer["reason"].as_str().unwrap_or("")
        ));
        let output = json!(answer.to_string());
        api.events.lock().unwrap().insert(
            id.clone(),
            json!({ "id": id, "input": format!("issue {item} {SENTINEL}"), "output": output }),
        );
        let v = &r["verdict"];
        let dims: Vec<Value> = v["dimensions"]
            .as_object()
            .expect("dimensions")
            .iter()
            .map(|(k, x)| json!({ "key": k, "value": x, "weight": 1.0 }))
            .collect();
        api.scores.lock().unwrap().push(json!({
            "id": format!("{id}-verdict"), "project_id": "lab", "event_id": id,
            "rubric": "issue-triage", "rubric_id": RUBRIC, "kind": "compare_cell",
            "value": v["overall"], "max": 1.0, "pass": v["pass"],
            "detail": { "dimensions": dims }, "scored_by": judge,
            "created_at": "2026-12-13T16:33:35.000000000Z",
        }));
        let reference = &expected[item];
        let pass = score_against_reference(&policy.rule, &output, reference).expect("comparable");
        let decided = OutcomeDecision {
            pass,
            reference: Some(reference.clone()),
            signal: "labels_applied".into(),
            outcome_id: format!("{id}-labels"),
            observed_at: Timestamp::now(),
        };
        let label = derived_label(&policy, &id, &decided, Timestamp::now());
        api.labels.lock().unwrap().push(json!(label));
    }
    api.policies.lock().unwrap().push(json!(policy));
    api.benchmarks.lock().unwrap().push(json!({
        "id": "bench-lab", "project_id": "lab", "name": "issue-triage", "rubric": "",
        "judge_model": judge, "target": [], "dataset": [], "rubric_id": RUBRIC,
        "created_at": "2026-12-13T00:00:00.000000000Z",
    }));
    expected
}

#[test]
fn spec_propose_on_lab_one_adds_eleven_proven_cases_and_no_text() {
    let (api, base) = start();
    let expected = seed(&api);
    assert_eq!(api.events.lock().unwrap().len(), 144);
    let dir = scratch("lab");
    let out = dir.join("evals").join("issue-triage.proposal.json");
    let md = dir.join("proposal.md");
    let (out_s, md_s) = (
        out.to_string_lossy().to_string(),
        md.to_string_lossy().to_string(),
    );
    let http = crate::http::client().expect("client");
    propose(
        &cli(&base),
        &http,
        &ProposeArgs {
            benchmark: Some("bench-lab"),
            spec: None,
            runs: 5,
            from: "stats,outcomes,replays,regression",
            // Both sides are 0/1-like on this dimension, so the midpoint binarizes them.
            threshold: Some(0.5),
            out: Some(&out_s),
            md: Some(&md_s),
        },
    )
    .expect("spec propose");

    let text = std::fs::read_to_string(&out).expect("proposal file");
    let review = std::fs::read_to_string(&md).expect("review copy");
    // The file holds ids and hashes: neither an input nor an answer is in it.
    for doc in [&text, &review] {
        assert!(
            !doc.contains(SENTINEL),
            "traffic text leaked into the proposal"
        );
        assert!(
            !doc.contains("issue 1"),
            "an input leaked into the proposal"
        );
        // `sig` is a key of every served answer and of no reference (those say `sigs`).
        assert!(
            !doc.contains("\"sig\""),
            "an answer leaked into the proposal"
        );
    }
    let p = read_proposal(&out_s).expect("typed");
    let ev = p.evidence.as_ref().expect("evidence");
    // 21 answers the judge passed and the maintainers' triage failed, on 11 distinct issues.
    assert_eq!((ev.add.rows, ev.add.inputs), (21, 11));
    assert_eq!(ev.signals["judge_vs_outcome"].rows, 21);
    assert_eq!(p.add.len(), 11);
    let mut hard = BTreeSet::new();
    for e in &p.add {
        let item = item_of(&e.source.event);
        let proof = e
            .proof
            .as_ref()
            .unwrap_or_else(|| panic!("{}: no proof", e.id));
        assert_eq!(proof.served, "fail", "{}", e.id);
        assert_eq!(proof.reference, "pass", "{}", e.id);
        assert_eq!(proof.policy, "github-labels@v1");
        assert_eq!(
            proof.served_answers, e.rows,
            "every row here failed the reference"
        );
        assert_eq!(e.also.len() as u32 + 1, e.rows);
        assert!(e.also.iter().all(|a| item_of(a) == item), "{:?}", e.also);
        assert_eq!(e.expected.as_ref(), Some(&expected[item]), "{item}");
        assert_eq!(e.mined.signal, "judge_vs_outcome");
        assert_eq!(e.mined.dimension.as_deref(), Some(DIMENSION));
        assert_eq!(e.source.sha256.len(), 64);
        match e.tier {
            Some(CaseClass::Hard) => {
                hard.insert(item.to_string());
            }
            Some(CaseClass::Separating) => {}
            other => panic!("{item}: tier {other:?}"),
        }
    }
    assert_eq!(hard.iter().map(String::as_str).collect::<Vec<_>>(), HARD);
    // The reverse direction: the judge failed two answers the maintainers' triage accepted, both
    // on one issue. Reported, not proposed.
    assert_eq!(ev.withheld.len(), 1);
    assert_eq!(item_of(&ev.withheld[0].event), "142440");
    assert_eq!(ev.withheld[0].also.len(), 1);
    // Nothing was folded from runs (the Lab benchmark has none), so nothing is retired.
    assert!(p.retire.is_empty() && p.keep.is_empty() && p.runs.is_empty());
    assert!(
        review.contains("21 mined row(s) are 11 distinct input(s)"),
        "{review}"
    );

    // `spec apply`, then `bench --spec`: the mined spec parses and runs against the server that
    // holds its events.
    let spec = dir.join("lighttrack.yml");
    let spec_s = spec.to_string_lossy().to_string();
    let cases =
        "cases:\n  # authored by hand\n  - { id: authored, input: \"2+2?\", expected: \"4\" }\n";
    std::fs::write(&spec, spec_text(&base, cases)).expect("write spec");
    apply(
        &cli(&base),
        &http,
        &ApplyArgs {
            proposal: &out_s,
            spec: &spec_s,
            inline: false,
        },
    )
    .expect("spec apply");
    let applied = std::fs::read_to_string(&spec).expect("spec");
    assert!(applied.starts_with("# mined-spec fixture\n"), "{applied}");
    assert!(
        !applied.contains(SENTINEL) && !applied.contains("issue 1"),
        "{applied}"
    );
    assert_eq!(applied.matches("source:").count(), 11, "{applied}");

    let (code, report) = gate(&base, &spec_s, None, None);
    // A first run of a changed spec has no baseline: unverified, by design.
    assert_eq!(code, 4, "{report}");
    assert_eq!(report["partial"], json!(false), "{report}");
    assert!(
        report.get("unresolved").is_none(),
        "every event was on this server"
    );
    let asked = api.asked.lock().unwrap().clone();
    assert_eq!(asked.len(), 12);
    assert_eq!(asked.iter().filter(|a| a.contains(SENTINEL)).count(), 11);
    let runs = api.runs.lock().unwrap().clone();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0]["n_cases"], json!(12), "{}", runs[0]);
    assert_eq!(
        runs[0]["pass_rate"],
        json!(1.0),
        "the echo target answers the reference"
    );
    let ids: Vec<&str> = runs[0]["report"]["cases"]
        .as_array()
        .expect("cases")
        .iter()
        .filter_map(|c| c["id"].as_str())
        .collect();
    assert_eq!(ids.len(), 12);
    assert_eq!(ids[0], "authored");
    assert!(ids[1..].iter().all(|i| i.starts_with("mined-")), "{ids:?}");
    std::fs::remove_dir_all(&dir).ok();
}
