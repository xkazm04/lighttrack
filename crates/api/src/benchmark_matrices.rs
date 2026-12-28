//! The stored cross-target verdict of a comparison run: written by the runner once every target of
//! a matrix has reported, read by anyone who can read the benchmark.
//!
//! A compare posts one run per target as each finishes (so a crash mid-matrix still records the
//! finished ones); the frontier, the cheapest-sufficient recommendation with its caveats, the tier
//! discrimination and the effort curve exist only once all of them are in, and used to be printed
//! and lost. This is where they live.

use axum::{
    extract::{Path, Query, State},
    http::HeaderMap,
    Json,
};
use lighttrack_core::time::Timestamp;
use serde::Deserialize;

use lighttrack_core::BenchmarkMatrix;

use crate::benchmarks::load_benchmark_authorized;
use crate::error::ApiError;
use crate::guards::authenticate;
use crate::state::{spawn_db, AppState};

/// The path keyword that means "the newest matrix of this benchmark".
const LATEST: &str = "latest";

/// Record a finished comparison's matrix verdict. Needs `manage`, like the run reports it summarizes:
/// the verdict is evidence a promotion decision reads, so an ingest/read key must not forge one.
/// The benchmark and project come from the authorized benchmark, never from the body.
pub(crate) async fn post_benchmark_matrix(
    State(st): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(mut m): Json<BenchmarkMatrix>,
) -> Result<Json<BenchmarkMatrix>, ApiError> {
    let p = authenticate(&st, &headers).await?;
    crate::auth_scopes::ensure_scope(&p, lighttrack_core::Scope::Manage)?;
    let bench = load_benchmark_authorized(&st, &p, &id).await?;
    m.benchmark_id = bench.id;
    m.project_id = bench.project_id;
    m.created_at = Timestamp::now();
    m.validate().map_err(ApiError::bad_request)?;
    if m.id == LATEST {
        return Err(ApiError::bad_request(format!(
            "'{LATEST}' is reserved, not an id"
        )));
    }
    let store = st.store.clone();
    let m2 = m.clone();
    spawn_db(move || store.create_benchmark_matrix(&m2)).await?;
    Ok(Json(m))
}

/// One matrix by id, or the newest with `latest`. A foreign benchmark's matrix is a 404, the same
/// as a missing one.
pub(crate) async fn get_benchmark_matrix(
    State(st): State<AppState>,
    headers: HeaderMap,
    Path((id, matrix_id)): Path<(String, String)>,
) -> Result<Json<BenchmarkMatrix>, ApiError> {
    let p = authenticate(&st, &headers).await?;
    load_benchmark_authorized(&st, &p, &id).await?;
    let store = st.store.clone();
    let sc = p.scope_owned();
    let (bid, mid) = (id.clone(), matrix_id.clone());
    let found = spawn_db(move || {
        let want = (mid != LATEST).then_some(mid.as_str());
        store.get_benchmark_matrix(sc.as_deref().into(), &bid, want)
    })
    .await?;
    found.map(Json).ok_or_else(|| {
        ApiError::not_found(format!(
            "benchmark '{id}' has no matrix '{matrix_id}' (a comparison run produces one; \
             single-target and simple runs do not)"
        ))
    })
}

#[derive(Deserialize)]
pub(crate) struct ListParams {
    limit: Option<usize>,
}

/// A benchmark's matrices, newest first.
pub(crate) async fn list_benchmark_matrices(
    State(st): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(q): Query<ListParams>,
) -> Result<Json<Vec<BenchmarkMatrix>>, ApiError> {
    let p = authenticate(&st, &headers).await?;
    load_benchmark_authorized(&st, &p, &id).await?;
    let store = st.store.clone();
    let sc = p.scope_owned();
    let limit = q.limit.unwrap_or(20).clamp(1, 200);
    let v =
        spawn_db(move || store.list_benchmark_matrices(sc.as_deref().into(), &id, limit)).await?;
    Ok(Json(v))
}
