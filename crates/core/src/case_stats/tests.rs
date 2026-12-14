use super::*;

fn obs(case: u32, target: &str, pass: bool) -> CaseObservation {
    CaseObservation {
        case,
        case_id: None,
        target: target.into(),
        pass,
        judge_check: None,
    }
}

fn class_of(stats: &CaseStats, case: u32) -> Option<CaseClass> {
    stats
        .cases
        .iter()
        .find(|c| c.case == case)
        .and_then(|c| c.class)
}

#[test]
fn the_three_classes_are_decided_over_every_cell() {
    let stats = fold(&[
        obs(1, "a", true),
        obs(1, "b", true),
        obs(2, "a", false),
        obs(2, "b", false),
        obs(3, "a", true),
        obs(3, "b", false),
    ]);
    assert_eq!(stats.targets, vec!["a", "b"]);
    assert_eq!(class_of(&stats, 1), Some(CaseClass::Saturated));
    assert_eq!(class_of(&stats, 2), Some(CaseClass::Hard));
    assert_eq!(class_of(&stats, 3), Some(CaseClass::Separating));
    assert_eq!(
        stats.counts,
        ClassCounts {
            separating: 1,
            hard: 1,
            saturated: 1,
            ..Default::default()
        }
    );
}

/// "Every target passes in every run": one failed run of one target is enough to keep a case
/// out of `saturated`, and it is flagged as that target disagreeing with itself.
#[test]
fn one_failed_run_keeps_a_case_from_saturating() {
    let stats = fold(&[
        obs(1, "a", true),
        obs(1, "a", false),
        obs(1, "b", true),
        obs(1, "b", true),
    ]);
    let c = &stats.cases[0];
    assert_eq!(c.class, Some(CaseClass::Separating));
    assert!(c.unstable);
    assert_eq!(
        c.targets[0],
        TargetCell {
            target: "a".into(),
            runs: 2,
            passes: 1
        }
    );
}

/// A missing cell is not a pass and not a fail. The case stays unclassified and is never
/// retired on it.
#[test]
fn a_target_that_never_judged_a_case_leaves_it_unclassified() {
    let stats = fold(&[obs(1, "a", true), obs(1, "b", true), obs(2, "a", true)]);
    let c = &stats.cases[1];
    assert_eq!(c.class, None);
    assert_eq!(c.unmeasured, vec!["b"]);
    assert_eq!(c.disposition(), Disposition::Keep);
    assert_eq!(stats.counts.unclassified, 1);
}

#[test]
fn a_contradicted_saturated_case_is_kept_and_names_its_source() {
    let mut flagged = obs(1, "a", true);
    flagged.judge_check = Some("outcome:github-labels@v1".into());
    flagged.case_id = Some("issue-7".into());
    let stats = fold(&[
        flagged,
        obs(1, "b", true),
        obs(2, "a", true),
        obs(2, "b", true),
    ]);
    assert_eq!(stats.cases[0].disposition(), Disposition::KeepJudgeCheck);
    assert_eq!(stats.cases[0].id.as_deref(), Some("issue-7"));
    assert_eq!(
        stats.cases[0].judge_check_sources,
        vec!["outcome:github-labels@v1"]
    );
    assert_eq!(stats.cases[1].disposition(), Disposition::Retire);
    assert_eq!(stats.counts.judge_check, 1);
}

/// The class is a persisted word (a proposal file and a case's `tier` carry it).
#[test]
fn class_wire_strings_are_frozen() {
    for (c, wire) in [
        (CaseClass::Separating, "\"separating\""),
        (CaseClass::Hard, "\"hard\""),
        (CaseClass::Saturated, "\"saturated\""),
    ] {
        assert_eq!(serde_json::to_string(&c).unwrap(), wire);
        assert_eq!(format!("\"{}\"", c.as_str()), wire);
    }
    assert!(serde_json::from_str::<CaseClass>("\"holdout\"").is_err());
    assert_eq!(CaseClass::ALL.len(), 3);
}

#[test]
fn nothing_observed_is_nothing_claimed() {
    assert_eq!(fold(&[]), CaseStats::default());
}
