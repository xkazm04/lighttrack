//! The request bodies `lt demo` posts, built purely so they can be tested without a server.
//!
//! Every id is derived from (project, item, target), so a second run resends byte-identical bodies
//! and the API's replay rule answers them with the stored rows: the demo is idempotent without a
//! delete endpoint.

use serde_json::{json, Value};

use super::aggregate::{TargetAgg, TRIAGE_DIM};
use super::derive::Cell;
use super::pack::{Pack, Target};

pub(crate) const BENCHMARK_NAME: &str = "issue-triage (recorded)";

pub(crate) fn slug(s: &str) -> String {
    s.chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

pub(crate) fn event_id(project: &str, cell: &Cell) -> String {
    format!(
        "demo-{project}-{}-{}",
        slug(&cell.item.id),
        slug(&cell.row.target)
    )
}

pub(crate) fn run_id(project: &str, target: &str) -> String {
    format!("demo-{project}-run-{}", slug(target))
}

pub(crate) fn labeler(repo: &str) -> String {
    format!("maintainers@{repo}")
}

pub(crate) fn provenance_note(pack: &Pack) -> String {
    format!(
        "provenance: recorded {} with LightTrack {} ({}); replayed by `lt demo`",
        pack.recording.recorded_at, pack.recording.version, pack.recording.sha
    )
}

pub(crate) fn event(project: &str, pack: &Pack, cell: &Cell) -> Value {
    let row = cell.row;
    let target = pack.recording.targets.iter().find(|t| t.id == row.target);
    let mut ev = json!({
        "id": event_id(project, cell),
        "project_id": project,
        "provider": target.map_or("unknown", |t| t.provider.as_str()),
        "model": target.map_or(row.target.as_str(), |t| t.model.as_str()),
        "name": pack.case.name,
        "operation": "chat",
        "input": cell.input,
        "output": row.output,
        "tags": ["demo"],
        "metadata": {
            "demo": true, "provenance": "recorded", "case": pack.case.name,
            "item": cell.item.id, "target": row.target,
            "recorded_at": pack.recording.recorded_at,
        },
    });
    // Absent stays absent: a missing cost is unpriced and a missing usage is unreported, and
    // sending `0` for either would be a measurement nobody took.
    if let Some(u) = &row.usage {
        ev["usage"] = u.clone();
    }
    if let Some(l) = row.latency_ms {
        ev["latency_ms"] = json!(l);
    }
    if let Some(c) = row.cost_usd {
        ev["cost_usd"] = json!(c);
    }
    if let Some(e) = target.and_then(|t| t.effort.as_deref()) {
        ev["metadata"]["effort"] = json!(e);
    }
    ev
}

/// The recorded verdict as a stored score on its event, its dimensions carried so a calibration can
/// pair `triage_correct` with the maintainers' label on the same event.
pub(crate) fn score(project: &str, pack: &Pack, cell: &Cell, rubric_id: &str) -> Value {
    let v = &cell.row.verdict;
    let dims: Vec<Value> = v
        .dimensions
        .iter()
        .map(|(k, x)| json!({ "key": k, "value": x, "weight": pack.weight(k) }))
        .collect();
    let id = event_id(project, cell);
    let mut s = json!({
        "id": format!("{id}-verdict"),
        "project_id": project,
        "event_id": id,
        "rubric": format!("{BENCHMARK_NAME}:{}#case{}", cell.row.target, cell.case_index),
        "rubric_id": rubric_id,
        "kind": "compare_cell",
        "run_id": run_id(project, &cell.row.target),
        "case_index": cell.case_index,
        "value": v.overall,
        "max": 1.0,
        "pass": v.pass,
        "reasoning": "recorded verdict, replayed from the bundled Lab run",
        "detail": { "dimensions": dims, "notes": [provenance_note(pack)] },
        "scored_by": pack.recording.judge,
    });
    if let Some(c) = v.judge_cost_usd {
        s["cost_usd"] = json!(c);
    }
    s
}

/// The maintainers' label on a cell. With several judges it carries no rubric: a label formed under
/// one rubric pairs only with that rubric's verdicts, while a rubric-less one calibrates every judge
/// reading the same answers — written once, it serves them all.
pub(crate) fn label(project: &str, pack: &Pack, cell: &Cell, rubric_id: &str) -> Value {
    let id = event_id(project, cell);
    let mut l = json!({
        "id": format!("{id}-label"),
        "project_id": project,
        "subject": format!("event:{id}"),
        "value": cell.label,
        "dimensions": [{ "key": TRIAGE_DIM, "value": cell.label, "weight": pack.weight(TRIAGE_DIM) }],
        "labeler": labeler(&pack.case.repo),
        "note": format!(
            "derived from the maintainers' /kind and /sig on {}#{}",
            pack.case.repo, cell.item.id
        ),
    });
    if !pack.multi_judge() {
        l["rubric_id"] = json!(rubric_id);
    }
    l
}

pub(crate) fn benchmark(pack: &Pack, rubric_id: &str, dataset: Vec<Value>) -> Value {
    let targets: Vec<Value> = pack
        .recording
        .targets
        .iter()
        .map(|t| target(pack, t))
        .collect();
    json!({
        "name": BENCHMARK_NAME,
        "rubric_id": rubric_id,
        "judge_model": pack.recording.judge,
        "targets": targets,
        "dataset": dataset,
    })
}

fn target(pack: &Pack, t: &Target) -> Value {
    let mut v = json!({
        "provider": t.provider, "model": t.model, "label": t.id,
        "system_prompt": pack.case.system_prompt,
    });
    if let Some(e) = &t.effort {
        v["effort"] = json!(e);
    }
    v
}

/// One benchmark run per target. `cost_usd` is a required number on a run, so an unpriced target
/// records `0` there and says `unpriced` in its report — the report is what to read.
pub(crate) fn run(
    project: &str,
    bench_id: &str,
    pack: &Pack,
    rubric_id: &str,
    a: &TargetAgg,
) -> Value {
    let mut r = json!({
        "id": run_id(project, &a.target),
        "benchmark_id": bench_id,
        "started_at": pack.recording.recorded_at,
        "finished_at": pack.recording.recorded_at,
        "n_cases": a.n,
        "mean_score": a.mean_overall,
        "pass_rate": a.pass_rate,
        "cost_usd": a.cost_usd.unwrap_or(0.0),
        "status": "no_baseline",
        "total_tokens": a.tokens,
        "report": {
            "provenance": "recorded", "case": pack.case.name, "target": a.target,
            "judge_model": pack.recording.judge, "rubric_id": rubric_id,
            "recorded_at": pack.recording.recorded_at,
            "lighttrack": { "version": pack.recording.version, "sha": pack.recording.sha },
            "kind_accuracy": a.kind_acc,
            "triage_correct_judge": a.triage_judge,
            "triage_correct_maintainers": a.triage_maint,
            "unpriced_cases": a.unpriced,
            "cost_unpriced": a.cost_usd.is_none(),
        },
    });
    if let Some(p) = a.p50_ms {
        r["p50_latency_ms"] = json!(p);
    }
    if let Some(p) = a.p95_ms {
        r["p95_latency_ms"] = json!(p);
    }
    r
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;
    use crate::demo::derive::cells;
    use crate::demo::fixture;
    use crate::demo::github::IssueText;

    fn all_texts(pack: &Pack) -> HashMap<String, IssueText> {
        let t = |id: &str| IssueText {
            title: format!("t{id}"),
            body: "b".into(),
        };
        pack.case
            .items
            .iter()
            .map(|i| (i.id.clone(), t(&i.id)))
            .collect()
    }

    #[test]
    fn ids_are_deterministic_and_url_safe() {
        let pack = fixture::pack();
        let cs = cells(&pack, &all_texts(&pack));
        assert_eq!(
            event_id("demo-triage", &cs[0]),
            "demo-demo-triage-1000-claude-opus-low"
        );
        assert_eq!(run_id("p", "codex/gpt-5@low"), "demo-p-run-codex-gpt-5-low");
    }

    #[test]
    fn absent_cost_and_judge_cost_stay_absent() {
        let pack = fixture::pack();
        let cs = cells(&pack, &all_texts(&pack));
        let codex = cs
            .iter()
            .find(|c| c.row.target.starts_with("codex"))
            .expect("codex");
        let ev = event("p", &pack, codex);
        assert!(ev.get("cost_usd").is_none(), "unpriced is not $0");
        assert_eq!(ev["provider"], "codex");
        assert_eq!(ev["metadata"]["provenance"], "recorded");
        assert_eq!(ev["metadata"]["effort"], "low");
        let s = score("p", &pack, codex, "r1");
        assert!(s.get("cost_usd").is_none());
        assert_eq!(s["event_id"], ev["id"]);
        assert_eq!(s["scored_by"], "anthropic/claude-fable-5-2");
        let triage = s["detail"]["dimensions"]
            .as_array()
            .and_then(|d| d.iter().find(|d| d["key"] == TRIAGE_DIM))
            .expect("triage dim");
        assert_eq!(triage["weight"], 2.0);
    }

    #[test]
    fn the_label_pairs_with_its_event_on_the_triage_dimension() {
        let pack = fixture::pack();
        let cs = cells(&pack, &all_texts(&pack));
        let l = label("p", &pack, &cs[0], "r1");
        assert_eq!(l["subject"], format!("event:{}", event_id("p", &cs[0])));
        assert_eq!(l["labeler"], "maintainers@kubernetes/kubernetes");
        assert_eq!(l["dimensions"][0]["key"], TRIAGE_DIM);
        assert_eq!(l["value"], 1.0);
    }
}
