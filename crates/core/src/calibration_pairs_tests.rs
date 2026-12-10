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
