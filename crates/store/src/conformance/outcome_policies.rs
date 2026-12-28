//! `Surface::Outcomes`: outcome policies and the outcome-sourced trust lookup (track residue, M32).
//!
//! What is pinned here:
//!
//! 1. **A policy version is written once.** A taken `(project, name, version)` is a conflict, and
//!    the stored rule is the first one — a derived label names the version that produced it.
//! 2. **`version = None` is the newest**, per project and per name.
//! 3. **The two trust lookups never answer for each other.** `latest_calibration` reads only
//!    human-sourced records and `latest_outcome_calibration` only outcome-sourced ones, however
//!    the two are interleaved in time. This is the whole partition between "people agreed with
//!    this judge" and "the world did".

use std::collections::BTreeMap;

use lighttrack_core::time::{Duration, Timestamp};

use lighttrack_core::{
    new_id, Comparator, CompareOp, OutcomePolicy, PolicyRule, Precedence, SignalMeaning,
    OUTCOME_POLICY_SCHEMA,
};

use super::labels::sample_calibration;
use crate::{Result, Scope, Store, StoreError};

pub(super) fn sample_policy(project: &str, name: &str, version: u32) -> OutcomePolicy {
    let mut signals = BTreeMap::new();
    signals.insert("labels_applied".to_string(), SignalMeaning::Reference);
    signals.insert("reverted".to_string(), SignalMeaning::Fail);
    OutcomePolicy {
        project_id: project.to_string(),
        name: name.to_string(),
        version,
        rule: PolicyRule {
            schema: OUTCOME_POLICY_SCHEMA.to_string(),
            signals,
            settle_secs: 3600,
            precedence: Precedence::Latest,
            rubric_id: Some("rb-triage".to_string()),
            dimension: Some("triage_correct".to_string()),
            reference: vec![Comparator {
                answer_ptr: "/kind".to_string(),
                ref_ptr: "/kind".to_string(),
                op: CompareOp::NormalizedEqual,
            }],
        },
        created_at: Timestamp::now(),
    }
}

pub(super) fn outcome_policies(store: &dyn Store) -> Result<()> {
    versions(store)?;
    trust_lookups_are_partitioned(store)
}

fn versions(store: &dyn Store) -> Result<()> {
    let pid = new_id();
    let other = new_id();
    assert!(
        store
            .get_outcome_policy(&pid, "github-labels", None)?
            .is_none(),
        "no policy yet is Ok(None), not an error"
    );

    let v1 = sample_policy(&pid, "github-labels", 1);
    store.put_outcome_policy(&v1)?;
    let got = store
        .get_outcome_policy(&pid, "github-labels", Some(1))?
        .expect("v1 reads back");
    assert_eq!(got.rule, v1.rule, "the rule round-trips whole");
    assert_eq!((got.name.as_str(), got.version), ("github-labels", 1));

    // The same key again, with a different rule: refused, and the first rule stands.
    let mut edited = sample_policy(&pid, "github-labels", 1);
    edited.rule.settle_secs = 1;
    assert!(
        matches!(
            store.put_outcome_policy(&edited),
            Err(StoreError::Conflict(_))
        ),
        "a taken (project, name, version) must be a Conflict"
    );
    let still = store
        .get_outcome_policy(&pid, "github-labels", Some(1))?
        .expect("v1 still there");
    assert_eq!(still.rule.settle_secs, 3600, "a version is never edited");

    let mut v2 = sample_policy(&pid, "github-labels", 2);
    v2.rule.settle_secs = 60;
    store.put_outcome_policy(&v2)?;
    let newest = store
        .get_outcome_policy(&pid, "github-labels", None)?
        .expect("newest");
    assert_eq!(newest.version, 2, "None is the newest version");
    assert_eq!(newest.rule.settle_secs, 60);
    assert!(store
        .get_outcome_policy(&pid, "github-labels", Some(3))?
        .is_none());

    // Another name, and the same name in another project, are other policies.
    store.put_outcome_policy(&sample_policy(&pid, "thumbs", 1))?;
    store.put_outcome_policy(&sample_policy(&other, "github-labels", 1))?;
    assert_eq!(
        store
            .get_outcome_policy(&other, "github-labels", None)?
            .expect("other project's")
            .version,
        1,
        "a project never reads another project's newer version"
    );

    let listed: Vec<(String, u32)> = store
        .list_outcome_policies(Scope::Project(&pid))?
        .into_iter()
        .map(|p| (p.name, p.version))
        .collect();
    assert_eq!(
        listed,
        vec![
            ("github-labels".to_string(), 2),
            ("github-labels".to_string(), 1),
            ("thumbs".to_string(), 1),
        ],
        "by name, newest version first, confined to the scope"
    );
    assert!(store
        .list_outcome_policies(Scope::Project(&new_id()))?
        .is_empty());
    assert!(
        store.list_outcome_policies(Scope::Operator)?.len() >= 4,
        "the operator scope lists every project's"
    );
    Ok(())
}

fn trust_lookups_are_partitioned(store: &dyn Store) -> Result<()> {
    let pid = new_id();
    let judge = format!("conformance/{}", new_id());
    let now = Timestamp::now();
    let lookup_human = || store.latest_calibration(&pid, None, &judge, None);
    let lookup_outcome = || store.latest_outcome_calibration(&pid, None, &judge, None);

    assert!(lookup_outcome()?.is_none());

    let mut human = sample_calibration(&pid, &judge);
    human.created_at = now - Duration::hours(2);
    store.insert_calibration(&human)?;
    assert!(
        lookup_outcome()?.is_none(),
        "a human-sourced record is never an outcome-sourced one"
    );

    // Newer than the human record: were the lookup one query with a filter applied afterwards,
    // this row would shadow the human one and the judge would read as unknown.
    let mut derived = sample_calibration(&pid, &judge);
    derived.kappa = 0.31;
    derived.trusted = false;
    derived.label_source = Some("outcome:github-labels@v1".to_string());
    derived.created_at = now - Duration::hours(1);
    store.insert_calibration(&derived)?;

    let h = lookup_human()?.expect("the human record");
    assert_eq!(h.id, human.id, "a newer outcome record must not shadow it");
    assert_eq!(h.label_source, None);
    let o = lookup_outcome()?.expect("the outcome record");
    assert_eq!(o.id, derived.id);
    assert_eq!(
        o.label_source.as_deref(),
        Some("outcome:github-labels@v1"),
        "the label source round-trips"
    );

    // And the other way round: a newer human record does not shadow the outcome one.
    let mut later = sample_calibration(&pid, &judge);
    later.created_at = now;
    store.insert_calibration(&later)?;
    assert_eq!(lookup_human()?.expect("human").id, later.id);
    assert_eq!(lookup_outcome()?.expect("outcome").id, derived.id);

    // Exact on the dimension, as the human lookup is.
    assert!(store
        .latest_outcome_calibration(&pid, None, &judge, Some("triage_correct"))?
        .is_none());

    let all = store.list_calibrations(Scope::Project(&pid), 10, None)?;
    assert_eq!(all.len(), 3, "the history lists both kinds");
    assert_eq!(
        all.iter().filter(|c| c.label_source.is_some()).count(),
        1,
        "and says which is which"
    );
    Ok(())
}
