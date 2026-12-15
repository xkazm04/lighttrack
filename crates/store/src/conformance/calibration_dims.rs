//! WP7 conformance: the two predicates a server-side calibration stands on.
//!
//! 1. **`latest_calibration` is exact on the dimension, `NULL` included.** A judge trusted on one
//!    rubric dimension (`containment`) is not trusted on the overall verdict, nor the reverse; and
//!    the record's provenance and evidence (class balance, repeatability) round-trip, or trust
//!    could not be re-derived on read.
//! 2. **`scored_by` and `dimension` actually narrow `list_scores_filtered`.** A backend that ignored
//!    them would pair another judge's verdicts (or legacy rows with no breakdown) into a κ.

use lighttrack_core::time::{Duration, Timestamp};

use lighttrack_core::{
    new_id, CalibrationEvidence, CalibrationProvenance, Repeatability, Score, ScoreDetail,
    ScoreDim, ScoreKind,
};

use crate::{Result, Scope, ScoreFilter, Store};

pub(super) fn dimension_is_part_of_the_key(
    store: &dyn Store,
    pid: &str,
    judge: &str,
    rubric: &str,
) -> Result<()> {
    let overall = store
        .latest_calibration(pid, Some(rubric), judge, None)?
        .expect("the overall record exists by now");

    let mut dim = super::labels::sample_calibration(pid, judge);
    dim.rubric_id = Some(rubric.to_string());
    dim.dimension = Some("containment".into());
    dim.provenance = CalibrationProvenance::ServerComputed;
    dim.evidence = Some(CalibrationEvidence {
        threshold: Some(0.5),
        agreement: Some(0.9),
        bias: Some(-0.05),
        // `calibrate --repeat`: rides in the same evidence blob, so a backend that rebuilt the blob
        // field by field would drop it here.
        repeatability: Some(Repeatability {
            repeats: 3,
            items: 38,
            flipped: 4,
            flip_rate: 4.0 / 38.0,
        }),
        ..CalibrationEvidence::from_counts(40, 25, 24)
    });
    dim.created_at = Timestamp::now() + Duration::seconds(5);
    store.insert_calibration(&dim)?;

    let still = store
        .latest_calibration(pid, Some(rubric), judge, None)?
        .expect("overall");
    assert_eq!(
        still.id, overall.id,
        "a newer dimension record must not answer for the overall verdict"
    );
    let got = store
        .latest_calibration(pid, Some(rubric), judge, Some("containment"))?
        .expect("the dimension's own record");
    assert_eq!(got.id, dim.id);
    assert_eq!(got.provenance, CalibrationProvenance::ServerComputed);
    assert_eq!(
        got.evidence, dim.evidence,
        "class balance and repeatability round-trip"
    );
    assert!(store
        .latest_calibration(pid, Some(rubric), judge, Some("persona"))?
        .is_none());
    assert_eq!(
        overall.provenance,
        CalibrationProvenance::ClientClaimed,
        "a record written without provenance reads as client-claimed"
    );
    Ok(())
}

pub(super) fn judge_and_dimension_filters(store: &dyn Store) -> Result<()> {
    let scope = new_id();
    let mk = |judge: &str, dims: Option<&[&str]>| Score {
        id: new_id(),
        project_id: scope.clone(),
        event_id: Some(new_id()),
        rubric: "r".into(),
        rubric_id: None,
        kind: ScoreKind::Trace,
        value: 0.5,
        max: 1.0,
        pass: None,
        reasoning: None,
        detail: dims.map(|d| ScoreDetail {
            dimensions: d
                .iter()
                .map(|k| ScoreDim {
                    key: (*k).into(),
                    value: 1.0,
                    weight: 1.0,
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        }),
        run_id: None,
        case_index: None,
        scored_by: judge.into(),
        cost_usd: None,
        created_at: Timestamp::now(),
    };
    store.insert_score(&mk("opus", Some(&["containment", "persona"])))?;
    store.insert_score(&mk("opus", Some(&["persona"])))?;
    store.insert_score(&mk("opus", None))?;
    store.insert_score(&mk("haiku", Some(&["containment"])))?;

    let by = |f: ScoreFilter| store.list_scores_filtered(Scope::Project(&scope), &f, 100);
    let opus = by(ScoreFilter {
        scored_by: Some("opus".into()),
        ..Default::default()
    })?;
    assert_eq!(opus.len(), 3, "scored_by narrows to one judge");
    let contained = by(ScoreFilter {
        dimension: Some("containment".into()),
        ..Default::default()
    })?;
    assert_eq!(
        contained.len(),
        2,
        "only verdicts whose breakdown carries the dimension; a row with no detail never matches"
    );
    let both = by(ScoreFilter {
        scored_by: Some("opus".into()),
        dimension: Some("containment".into()),
        ..Default::default()
    })?;
    assert_eq!(both.len(), 1);
    Ok(())
}
