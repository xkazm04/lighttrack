use super::*;
use serde_json::json;

fn score(ev: &str, value: f64, dims: Option<&[(&str, f64)]>, at: &str) -> Score {
    let mut v = json!({
        "event_id": ev, "rubric": "r", "value": value, "max": 1.0, "scored_by": "opus",
        "created_at": at,
    });
    if let Some(d) = dims {
        let dims: Vec<_> = d
            .iter()
            .map(|(k, x)| json!({"key": k, "value": x, "weight": 1.0}))
            .collect();
        v["detail"] = json!({ "dimensions": dims });
    }
    serde_json::from_value(v).expect("score")
}

fn label(ev: &str, value: f64, dims: &[(&str, f64)], rubric: Option<&str>) -> Label {
    let dims: Vec<_> = dims
        .iter()
        .map(|(k, x)| json!({"key": k, "value": x, "weight": 1.0}))
        .collect();
    let mut v = json!({
        "subject": {"type": "event", "id": ev}, "value": value, "dimensions": dims,
        "labeler": "h", "created_at": "2026-01-01T00:00:00Z",
    });
    if let Some(r) = rubric {
        v["rubric_id"] = json!(r);
    }
    serde_json::from_value(v).expect("label")
}

#[test]
fn overall_pairs_on_the_shared_subject_and_counts_the_rest() {
    let scores = [
        score("a", 0.9, None, "2026-01-01T00:00:00Z"),
        score("b", 0.2, None, "2026-01-01T00:00:00Z"),
        score("c", 0.5, None, "2026-01-01T00:00:00Z"),
    ];
    let labels = [
        label("a", 1.0, &[], None),
        label("b", 0.0, &[], None),
        label("z", 1.0, &[], None),
    ];
    let p = pair(&scores, &labels, &PairSpec::default());
    assert_eq!(p.pairs, vec![(1.0, 0.9), (0.0, 0.2)]);
    assert_eq!(p.subjects, vec!["a", "b"]);
    assert_eq!(p.skips.unlabelled_verdicts, 1);
    assert_eq!(p.skips.unjudged_labels, 1);
}

#[test]
fn a_dimension_pairs_dimension_to_dimension_and_legacy_rows_are_counted_not_zeroed() {
    let scores = [
        score(
            "a",
            0.9,
            Some(&[("containment", 0.0), ("persona", 1.0)]),
            "2026-01-01T00:00:00Z",
        ),
        score("b", 0.9, None, "2026-01-01T00:00:00Z"),
    ];
    let labels = [
        label("a", 0.0, &[("containment", 0.0)], None),
        label("b", 1.0, &[("containment", 1.0)], None),
    ];
    let spec = PairSpec {
        dimension: Some("containment".into()),
        rubric_id: None,
    };
    let p = pair(&scores, &labels, &spec);
    assert_eq!(p.pairs, vec![(0.0, 0.0)]);
    assert_eq!(p.skips.verdict_missing_dimension, 1);
}

#[test]
fn the_newest_verdict_wins_and_a_rubric_label_calibrates_only_its_rubric() {
    let scores = [
        score("a", 0.1, None, "2026-01-01T00:00:00Z"),
        score("a", 0.8, None, "2026-01-02T00:00:00Z"),
    ];
    let labels = [label("a", 1.0, &[], Some("rb"))];
    let none = pair(&scores, &labels, &PairSpec::default());
    assert!(
        none.pairs.is_empty(),
        "a rubric label never calibrates a freeform judge"
    );
    let spec = PairSpec {
        dimension: None,
        rubric_id: Some("rb".into()),
    };
    let p = pair(&scores, &labels, &spec);
    assert_eq!(p.pairs, vec![(1.0, 0.8)]);
    assert_eq!(p.skips.superseded_verdicts, 1);
}

/// A compare cell: anchored to a run and a case, never to an event.
fn cell(id: &str, value: f64, run: &str, case: u32) -> Score {
    serde_json::from_value(json!({
        "id": id, "rubric": "bench:t#case1", "kind": "compare_cell", "value": value, "max": 1.0,
        "scored_by": "anthropic/haiku", "run_id": run, "case_index": case,
        "created_at": "2026-01-01T00:00:00Z",
    }))
    .expect("cell")
}

fn score_label(score_id: &str, value: f64, at: &str) -> Label {
    serde_json::from_value(json!({
        "subject": {"type": "score", "id": score_id}, "value": value, "labeler": "h",
        "created_at": at,
    }))
    .expect("label")
}

/// A `score:<id>` label pairs with the verdict of that id; an event label still pairs by event;
/// a verdict with neither an event nor a label of its own is unanchored.
#[test]
fn a_label_on_a_verdict_pairs_with_that_verdict() {
    let scores = [
        cell("s1", 0.9, "run-a", 1),
        cell("s2", 0.3, "run-b", 1),
        cell("s3", 0.7, "run-a", 2),
        score("ev", 0.8, None, "2026-01-01T00:00:00Z"),
    ];
    let labels = [
        score_label("s1", 1.0, "2026-01-01T00:00:00Z"),
        // Relabelled: the newer opinion on the same verdict wins.
        score_label("s2", 1.0, "2026-01-01T00:00:00Z"),
        score_label("s2", 0.0, "2026-01-02T00:00:00Z"),
        score_label("gone", 1.0, "2026-01-01T00:00:00Z"),
        label("ev", 1.0, &[], None),
    ];
    let p = pair(&scores, &labels, &PairSpec::default());
    assert_eq!(p.pairs, vec![(1.0, 0.8), (1.0, 0.9), (0.0, 0.3)]);
    assert_eq!(p.subjects, vec!["ev", "score:s1", "score:s2"]);
    assert_eq!(p.anchors.len(), 3);
    assert_eq!(p.anchors[1].score_id, "s1");
    assert_eq!(p.anchors[1].run_id.as_deref(), Some("run-a"));
    assert_eq!(p.anchors[2].case_index, Some(1));
    assert_eq!(p.anchors[0].run_id, None, "an event verdict has no run");
    assert_eq!(p.skips.unanchored_verdicts, 1, "s3: no event, no label");
    assert_eq!(
        p.skips.unjudged_labels, 1,
        "the label on a verdict not in the set"
    );
    assert_eq!(p.skips.unlabelled_verdicts, 0);
}

/// A verdict that has an event AND its own label is one pair, on the label that names it.
#[test]
fn a_directly_labelled_verdict_is_not_also_paired_through_its_event() {
    let mut on_event = score("ev", 0.2, None, "2026-01-01T00:00:00Z");
    on_event.id = "s9".into();
    let labels = [
        label("ev", 1.0, &[], None),
        score_label("s9", 0.0, "2026-01-01T00:00:00Z"),
    ];
    let p = pair(&[on_event], &labels, &PairSpec::default());
    assert_eq!(p.pairs, vec![(0.0, 0.2)]);
    assert_eq!(p.subjects, vec!["score:s9"]);
    assert_eq!(
        p.skips.unjudged_labels, 1,
        "the event label found no other verdict"
    );
}

/// A rubric label on a verdict calibrates only its rubric, as an event label does.
#[test]
fn a_score_label_under_another_rubric_does_not_pair() {
    let mut l = score_label("s1", 1.0, "2026-01-01T00:00:00Z");
    l.rubric_id = Some("rb".into());
    let scores = [cell("s1", 0.9, "run-a", 1)];
    let none = pair(&scores, std::slice::from_ref(&l), &PairSpec::default());
    assert!(none.pairs.is_empty());
    assert_eq!(none.skips.unanchored_verdicts, 1);
    let spec = PairSpec {
        dimension: None,
        rubric_id: Some("rb".into()),
    };
    assert_eq!(pair(&scores, &[l], &spec).pairs, vec![(1.0, 0.9)]);
}
