//! `Surface::JudgeForge`: a split round-trips whole, its sealed half opens exactly once, and its
//! trials come back in the order they were tried.

use lighttrack_core::time::Timestamp;
use serde_json::json;

use lighttrack_core::{
    new_id, ForgeVerdict, HalfKappa, JudgeForgeResult, JudgeTrial, JudgeTrialKind, LabelSplit,
    SplitHalf, SplitUnseal,
};

use crate::{Result, Scope, Store, StoreError};

fn half(threshold: f64, kappa: f64) -> HalfKappa {
    HalfKappa {
        threshold,
        n: 72,
        kappa: Some(kappa),
        kappa_lo: Some(kappa - 0.2),
        kappa_hi: Some(kappa + 0.2),
        table: None,
    }
}

pub(super) fn sample_split(project: &str, rubric_id: &str) -> LabelSplit {
    LabelSplit {
        id: new_id(),
        project_id: project.to_string(),
        rubric_id: rubric_id.to_string(),
        judge: "anthropic/claude-conformance".to_string(),
        benchmark_id: None,
        pairs_digest: "d".repeat(64),
        train_n: 72,
        sealed_n: 68,
        train_cases: 18,
        sealed_cases: 17,
        train_stock: half(0.8, 0.55),
        unsealed_at: None,
        unsealed_trial_id: None,
        sealed_result: None,
        accepted_rubric_id: None,
        created_at: Timestamp::now(),
    }
}

pub(super) fn sample_trial(project: &str, split_id: &str, threshold: f64) -> JudgeTrial {
    JudgeTrial {
        id: new_id(),
        project_id: project.to_string(),
        split_id: split_id.to_string(),
        kind: JudgeTrialKind::Threshold,
        candidate: json!({ "threshold": threshold }),
        half: SplitHalf::Train,
        kappa: 0.61,
        kappa_lo: Some(0.4),
        kappa_hi: None,
        n: 72,
        evidence: Some(json!({ "table": { "pass_pass": 50.0 } })),
        cost_usd: Some(0.0),
        created_at: Timestamp::now(),
    }
}

pub(super) fn sample_unseal(trial: &JudgeTrial) -> SplitUnseal {
    SplitUnseal {
        trial_id: trial.id.clone(),
        result: JudgeForgeResult::new(trial, half(0.8, 0.5), half(0.9, 0.7), 0),
        at: Timestamp::now(),
    }
}

pub(super) fn judge_forge(store: &dyn Store, pid: &str) -> Result<()> {
    let (scope, other) = (Scope::Project(pid), new_id());
    let rubric = new_id();
    let mut s = sample_split(pid, &rubric);
    s.benchmark_id = Some(new_id());
    store.insert_label_split(&s)?;

    let got = store.get_label_split(scope, &s.id)?.expect("the split");
    assert_eq!(got, s, "a split round-trips whole, timestamps included");
    assert!(
        matches!(store.insert_label_split(&s), Err(StoreError::Conflict(_))),
        "a duplicate split id is a conflict"
    );
    assert!(store
        .get_label_split(Scope::Project(&other), &s.id)?
        .is_none());

    // A rubric's splits, newest first, never another rubric's or another project's.
    let mut newer = sample_split(pid, &rubric);
    newer.created_at = s.created_at + lighttrack_core::time::Duration::seconds(5);
    store.insert_label_split(&newer)?;
    store.insert_label_split(&sample_split(pid, &new_id()))?;
    let listed = store.list_label_splits(scope, &rubric, 10)?;
    let ids: Vec<&str> = listed.iter().map(|x| x.id.as_str()).collect();
    assert_eq!(ids, [newer.id.as_str(), s.id.as_str()]);
    assert_eq!(
        store.list_label_splits(scope, &rubric, 1)?.len(),
        1,
        "limit"
    );
    assert!(store
        .list_label_splits(Scope::Project(&other), &rubric, 10)?
        .is_empty());

    // Trials: oldest first, the split's own only, every field kept.
    let mut first = sample_trial(pid, &s.id, 0.9);
    let mut second = sample_trial(pid, &s.id, 0.5);
    second.created_at = first.created_at + lighttrack_core::time::Duration::seconds(1);
    second.kind = JudgeTrialKind::JudgeModel;
    second.candidate = json!({ "judge": "openai/gpt-conformance@low" });
    second.half = SplitHalf::Sealed;
    second.evidence = None;
    second.cost_usd = Some(0.25);
    first.kappa_hi = Some(0.8);
    store.insert_judge_trial(&second)?;
    store.insert_judge_trial(&first)?;
    store.insert_judge_trial(&sample_trial(pid, &newer.id, 0.7))?;
    assert!(matches!(
        store.insert_judge_trial(&first),
        Err(StoreError::Conflict(_))
    ));
    let trials = store.list_judge_trials(scope, &s.id)?;
    assert_eq!(trials, vec![first.clone(), second.clone()]);
    assert!(store
        .list_judge_trials(Scope::Project(&other), &s.id)?
        .is_empty());

    // Accepting needs an unseal first.
    assert!(
        !store.accept_label_split(scope, &s.id, "rubric-next")?,
        "a split that was never unsealed cannot be accepted"
    );

    // The sealed half opens once: the first call wins, the second changes nothing.
    let unseal = sample_unseal(&first);
    assert!(
        !store.unseal_label_split(Scope::Project(&other), &s.id, &unseal)?,
        "another project cannot open this split"
    );
    assert!(store.unseal_label_split(scope, &s.id, &unseal)?);
    let mut again = sample_unseal(&second);
    again.result.verdict = ForgeVerdict::NotBetter;
    assert!(
        !store.unseal_label_split(scope, &s.id, &again)?,
        "an unsealed split cannot be unsealed again"
    );
    let opened = store.get_label_split(scope, &s.id)?.expect("the split");
    assert_eq!(opened.unsealed_trial_id.as_deref(), Some(first.id.as_str()));
    assert_eq!(opened.sealed_result.as_ref(), Some(&unseal.result));
    assert!(opened.unsealed_at.is_some() && opened.accepted_rubric_id.is_none());
    assert!(
        store
            .get_label_split(scope, &newer.id)?
            .expect("the other split")
            .unsealed_at
            .is_none(),
        "unsealing one split leaves the rubric's other splits closed"
    );

    // Accepted once.
    assert!(!store.accept_label_split(Scope::Project(&other), &s.id, "rubric-next")?);
    assert!(store.accept_label_split(scope, &s.id, "rubric-next")?);
    assert!(!store.accept_label_split(scope, &s.id, "rubric-other")?);
    let accepted = store.get_label_split(scope, &s.id)?.expect("the split");
    assert_eq!(accepted.accepted_rubric_id.as_deref(), Some("rubric-next"));
    Ok(())
}
