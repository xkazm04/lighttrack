//! The score a non-primary judge's recorded verdict is seeded as: on the SAME event as the primary
//! verdict (so both pair with the one maintainers' label), under that judge's own rubric id, so a
//! calibration keyed (rubric, judge, dimension) reads it and nothing else.

use serde_json::{json, Value};

use super::bodies::{event_id, provenance_note, slug};
use super::derive::Cell;
use super::pack::{mechanical_dimensions, rubric_weight, Pack};
use super::pack_judges::Judge;

/// `None` when the recording carries no verdict by this judge on the cell (it failed on that row).
pub(crate) fn score(
    project: &str,
    pack: &Pack,
    judge: &Judge,
    cell: &Cell,
    rubric_id: &str,
) -> Option<Value> {
    let v = cell.row.verdict_of(&judge.key)?;
    // The benchmark's mechanical checks of the same answer, then what this judge said.
    let scored: Vec<(&str, f64)> = mechanical_dimensions(&judge.rubric)
        .filter_map(|d| d["key"].as_str())
        .filter_map(|k| Some((k, cell.row.verdict.dimension(k)?)))
        .chain(v.dimensions.iter().map(|(k, x)| (k.as_str(), *x)))
        .collect();
    let weight = |k: &str| rubric_weight(&judge.rubric, k);
    let total: f64 = scored.iter().map(|(k, _)| weight(k)).sum();
    let overall = if total > 0.0 {
        scored.iter().map(|(k, x)| weight(k) * x).sum::<f64>() / total
    } else {
        v.overall
    };
    // 0.7 is what the API gives a rubric that names no threshold.
    let line = judge.rubric["threshold"].as_f64().unwrap_or(0.7);
    let dims: Vec<Value> = scored
        .iter()
        .map(|(k, x)| json!({ "key": k, "value": x, "weight": weight(k) }))
        .collect();
    let ev = event_id(project, cell);
    let mut s = json!({
        "id": format!("{ev}-verdict-{}", slug(&judge.key)),
        "project_id": project,
        "event_id": ev,
        "rubric": format!("{}:{}#case{}", judge.rubric_name(), cell.row.target, cell.case_index),
        "rubric_id": rubric_id,
        // Not a benchmark cell: this judge scored the stored answers after the run
        // (`lt-runner calibrate --rubric-id`), so it carries no run id. It does name its case, so
        // the server's kappa interval resamples issues rather than the four answers to each.
        "case_index": cell.case_index,
        "kind": "rubric",
        "value": overall,
        "max": 1.0,
        "pass": overall >= line,
        "reasoning": format!(
            "recorded verdict of judge '{}' ({}), replayed from the bundled Lab run",
            judge.key, judge.label
        ),
        "detail": { "dimensions": dims, "notes": [provenance_note(pack)] },
        "scored_by": judge.judge,
    });
    if let Some(c) = v.judge_cost_usd {
        s["cost_usd"] = json!(c);
    }
    Some(s)
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;
    use crate::demo::aggregate::TRIAGE_DIM;
    use crate::demo::bodies;
    use crate::demo::derive::cells;
    use crate::demo::github::IssueText;
    use crate::demo::{fixture, fixture_v2};

    fn texts(pack: &Pack) -> HashMap<String, IssueText> {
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
    fn the_second_judge_scores_the_same_event_under_its_own_rubric() {
        let pack = fixture_v2::pack("bodies");
        let cs = cells(&pack, &texts(&pack));
        assert_eq!(cs.len(), 4);
        let second = &pack.judges[1];
        let scores: Vec<Value> = cs
            .iter()
            .filter_map(|c| score("p", &pack, second, c, "rj2"))
            .collect();
        assert_eq!(
            scores.len(),
            3,
            "the row it failed on is skipped, not invented"
        );
        for (s, c) in scores.iter().zip(&cs) {
            let primary = bodies::score("p", &pack, c, "rb1");
            assert_eq!(
                s["event_id"], primary["event_id"],
                "same answer, same event"
            );
            assert_ne!(s["id"], primary["id"]);
            assert_eq!(s["rubric_id"], "rj2");
            assert_eq!(s["scored_by"], "anthropic/claude-fable-5-2");
            assert_eq!(s["kind"], "rubric");
            assert!(s.get("run_id").is_none());
            let dims = s["detail"]["dimensions"].as_array().expect("dims");
            let dim = |k: &str| dims.iter().find(|d| d["key"] == k);
            assert_eq!(dim(TRIAGE_DIM).expect("judged")["weight"], 2.0);
            // The benchmark's mechanical check of the same answer, so the server can compare the
            // judge with the check alone.
            assert_eq!(dim("kind").expect("check")["value"], 1.0);
        }
        // kind 1.0 and triage 0.0, both weight 2: the stored overall matches its own breakdown.
        assert_eq!(scores[1]["value"], 0.5);
        assert_eq!(scores[0]["cost_usd"], 0.004);
        assert!(
            scores[1].get("cost_usd").is_none(),
            "unknown judge cost stays absent"
        );
        assert_eq!(
            scores[0]["id"],
            "demo-p-1000-claude-opus-low-verdict-sig-map"
        );
    }

    /// One label set serves every judge only if it names no rubric; a /1 label keeps its rubric.
    #[test]
    fn labels_name_a_rubric_only_when_one_judge_reads_them() {
        let v2 = fixture_v2::pack("labels");
        let c2 = cells(&v2, &texts(&v2));
        assert!(bodies::label("p", &v2, &c2[0], "rb1")
            .get("rubric_id")
            .is_none());
        let v1 = fixture::pack();
        let c1 = cells(&v1, &texts(&v1));
        assert_eq!(bodies::label("p", &v1, &c1[0], "rb1")["rubric_id"], "rb1");
    }
}
