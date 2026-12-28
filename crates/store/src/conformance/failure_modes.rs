//! `Surface::FailureModes`: the versioned failure-mode lists (M34).
//!
//! What is pinned here:
//!
//! 1. **A version is taken once**, also when several writers ask for it at the same instant.
//! 2. **A frozen list never changes.** Neither an edit nor a second freeze reaches it, and the
//!    record of who froze it is the first one's.
//! 3. **A foreign id is not found**, on the reads and on both writes.

use lighttrack_core::time::{Duration, Timestamp};
use lighttrack_core::{new_id, FailureMode, FailureTaxonomy, TaxonomyStatus};

use crate::{Result, Scope, Store, StoreError};

pub(super) fn sample_taxonomy(project: &str, name: &str, version: u32) -> FailureTaxonomy {
    let mode = |key: &str| FailureMode {
        key: key.to_string(),
        title: format!("Title of {key}"),
        definition: "The agent does the wrong thing.".to_string(),
        exclusions: vec!["A slow answer that was right.".to_string()],
        example_trace_ids: vec!["tr-example".to_string()],
    };
    FailureTaxonomy {
        id: new_id(),
        project_id: project.to_string(),
        name: name.to_string(),
        version,
        status: TaxonomyStatus::Draft,
        modes: vec![mode("wrong-tool"), mode("gave-up-early")],
        traces_read: 40,
        last_new_mode_at: Some(17),
        proposed_by: "model:conformance".to_string(),
        created_at: Timestamp::now(),
        frozen_at: None,
        frozen_by: None,
    }
}

pub(super) fn failure_taxonomies(store: &dyn Store) -> Result<()> {
    versions(store)?;
    one_writer_takes_a_version(store)?;
    frozen_is_final(store)?;
    tenancy(store)
}

fn versions(store: &dyn Store) -> Result<()> {
    let pid = new_id();
    let v1 = sample_taxonomy(&pid, "agent", 1);
    store.insert_failure_taxonomy(&v1)?;
    let got = store
        .get_failure_taxonomy(Scope::Project(&pid), &v1.id)?
        .expect("v1 reads back");
    assert_eq!(got.modes, v1.modes, "the modes round-trip whole");
    assert_eq!((got.name.as_str(), got.version), ("agent", 1));
    assert_eq!(got.status, TaxonomyStatus::Draft);
    assert_eq!((got.traces_read, got.last_new_mode_at), (40, Some(17)));
    assert_eq!(got.proposed_by, "model:conformance");
    assert_eq!((got.frozen_at, got.frozen_by), (None, None));

    assert!(
        matches!(
            store.insert_failure_taxonomy(&sample_taxonomy(&pid, "agent", 1)),
            Err(StoreError::Conflict(_))
        ),
        "a taken (project, name, version) must be a Conflict"
    );
    store.insert_failure_taxonomy(&sample_taxonomy(&pid, "agent", 2))?;
    store.insert_failure_taxonomy(&sample_taxonomy(&pid, "billing", 1))?;
    // The same name and version in another project is another list.
    store.insert_failure_taxonomy(&sample_taxonomy(&new_id(), "agent", 1))?;

    let listed: Vec<(String, u32)> = store
        .list_failure_taxonomies(Scope::Project(&pid), None)?
        .into_iter()
        .map(|t| (t.name, t.version))
        .collect();
    let want = [("agent", 2), ("agent", 1), ("billing", 1)];
    assert_eq!(
        listed,
        want.map(|(n, v)| (n.to_string(), v)),
        "by name, newest version first, confined to the scope"
    );
    Ok(())
}

fn one_writer_takes_a_version(store: &dyn Store) -> Result<()> {
    let pid = new_id();
    let results: Vec<Result<()>> = std::thread::scope(|s| {
        let writers: Vec<_> = (0..6)
            .map(|_| s.spawn(|| store.insert_failure_taxonomy(&sample_taxonomy(&pid, "race", 1))))
            .collect();
        writers
            .into_iter()
            .map(|w| w.join().expect("writer thread"))
            .collect()
    });
    let won = results.iter().filter(|r| r.is_ok()).count();
    let refused = results
        .iter()
        .filter(|r| matches!(r, Err(StoreError::Conflict(_))))
        .count();
    assert_eq!(
        (won, refused),
        (1, 5),
        "exactly one writer may take a version, and the rest are told: {results:?}"
    );
    Ok(())
}

fn frozen_is_final(store: &dyn Store) -> Result<()> {
    let pid = new_id();
    let mut t = sample_taxonomy(&pid, "agent", 1);
    store.insert_failure_taxonomy(&t)?;

    t.modes.truncate(1);
    t.modes[0].definition = "Edited while a draft.".to_string();
    t.traces_read = 55;
    assert!(
        store.update_failure_taxonomy(&t)?,
        "a draft may be edited in place"
    );
    let scope = Scope::Project(&pid);
    let edited = store.get_failure_taxonomy(scope, &t.id)?.expect("draft");
    assert_eq!((&edited.modes, edited.traces_read), (&t.modes, 55));

    let at = Timestamp::now();
    assert!(store.freeze_failure_taxonomy(scope, &t.id, at, "key-first")?);
    assert!(
        !store.freeze_failure_taxonomy(scope, &t.id, at + Duration::seconds(5), "key-second")?,
        "a frozen list is not frozen again"
    );
    t.modes[0].definition = "Edited after the freeze.".to_string();
    assert!(
        !store.update_failure_taxonomy(&t)?,
        "a frozen list is not edited"
    );
    let stored = store.get_failure_taxonomy(scope, &t.id)?.expect("frozen");
    assert_eq!(stored.status, TaxonomyStatus::Frozen);
    assert_eq!(stored.modes[0].definition, "Edited while a draft.");
    assert_eq!(stored.frozen_by.as_deref(), Some("key-first"));
    assert_eq!(
        stored.frozen_at.and_then(|t| t.timestamp_nanos_opt()),
        at.timestamp_nanos_opt()
    );

    store.insert_failure_taxonomy(&sample_taxonomy(&pid, "agent", 2))?;
    for (status, version) in [(TaxonomyStatus::Frozen, 1), (TaxonomyStatus::Draft, 2)] {
        let got = store.list_failure_taxonomies(scope, Some(status))?;
        assert_eq!(
            got.iter().map(|t| t.version).collect::<Vec<_>>(),
            vec![version],
            "the {} filter",
            status.as_str()
        );
    }
    Ok(())
}

fn tenancy(store: &dyn Store) -> Result<()> {
    let (mine, stranger) = (new_id(), new_id());
    let t = sample_taxonomy(&mine, "agent", 1);
    store.insert_failure_taxonomy(&t)?;
    let theirs = Scope::Project(&stranger);
    assert!(store.get_failure_taxonomy(theirs, &t.id)?.is_none());
    assert!(store.list_failure_taxonomies(theirs, None)?.is_empty());
    assert!(!store.freeze_failure_taxonomy(theirs, &t.id, Timestamp::now(), "k")?);
    let mut claimed = t.clone();
    claimed.project_id = stranger.clone();
    assert!(!store.update_failure_taxonomy(&claimed)?);

    let seen = store
        .get_failure_taxonomy(Scope::Operator, &t.id)?
        .expect("the operator sees every project's");
    assert_eq!(seen.status, TaxonomyStatus::Draft, "and nothing changed it");
    Ok(())
}
