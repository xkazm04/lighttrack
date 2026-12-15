//! The stored comparison-matrix verdict: round-trip, newest-first, tenant scoping, append-only.

use lighttrack_core::time::{Duration, Timestamp};
use serde_json::json;

use lighttrack_core::{new_id, BenchmarkMatrix};

use crate::{Result, Scope, Store, StoreError};

fn matrix(pid: &str, bench: &str, status: &str, age_secs: i64) -> BenchmarkMatrix {
    BenchmarkMatrix {
        id: new_id(),
        benchmark_id: bench.into(),
        project_id: pid.into(),
        status: status.into(),
        n_cases: 6,
        run_ids: vec![new_id(), new_id()],
        summary: json!({
            "targets": [{ "label": "a", "mean": 0.9 }, { "label": "b", "mean": 0.4 }],
            "frontier": { "non_dominated": ["a"] },
            "recommendation": { "label": "a", "caveats": ["two of six cases"] },
            "tier_discrimination": { "tiers": [{ "tier": "easy" }, { "tier": "hard" }] },
        }),
        created_at: Timestamp::now() - Duration::seconds(age_secs),
    }
}

pub(super) fn benchmark_matrices(store: &dyn Store, pid: &str) -> Result<()> {
    let bench = new_id();
    let older = matrix(pid, &bench, "partial", 60);
    let newer = matrix(pid, &bench, "passed", 0);
    store.create_benchmark_matrix(&older)?;
    store.create_benchmark_matrix(&newer)?;

    // The verdict reads back exactly as stored — summary and run ids included.
    let got = store
        .get_benchmark_matrix(Scope::Project(pid), &bench, Some(&older.id))?
        .expect("a stored matrix is found by id");
    assert_eq!(
        got.summary, older.summary,
        "the summary round-trips verbatim"
    );
    assert_eq!(got.run_ids, older.run_ids);
    assert_eq!((got.status.as_str(), got.n_cases), ("partial", 6));

    // `None` means the newest.
    let latest = store
        .get_benchmark_matrix(Scope::Project(pid), &bench, None)?
        .expect("latest exists");
    assert_eq!(latest.id, newer.id);
    let listed = store.list_benchmark_matrices(Scope::Project(pid), &bench, 10)?;
    assert_eq!(
        listed.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
        [newer.id.as_str(), older.id.as_str()],
        "newest first"
    );
    assert_eq!(
        store
            .list_benchmark_matrices(Scope::Project(pid), &bench, 1)?
            .len(),
        1,
        "the limit is honoured"
    );

    // Tenancy: another project reads nothing, and cannot tell the id exists.
    let other = new_id();
    assert!(store
        .get_benchmark_matrix(Scope::Project(&other), &bench, Some(&older.id))?
        .is_none());
    assert!(store
        .get_benchmark_matrix(Scope::Project(&other), &bench, None)?
        .is_none());
    assert!(store
        .list_benchmark_matrices(Scope::Project(&other), &bench, 10)?
        .is_empty());
    // A matrix id under the wrong benchmark is not found either.
    assert!(store
        .get_benchmark_matrix(Scope::Project(pid), &new_id(), Some(&older.id))?
        .is_none());

    // Append-only: the same id is a conflict, and the stored row is untouched.
    let mut dup = matrix(pid, &bench, "regressed", 0);
    dup.id = older.id.clone();
    assert!(matches!(
        store.create_benchmark_matrix(&dup),
        Err(StoreError::Conflict(_))
    ));
    assert_eq!(
        store
            .get_benchmark_matrix(Scope::Project(pid), &bench, Some(&older.id))?
            .expect("still there")
            .status,
        "partial"
    );
    Ok(())
}
