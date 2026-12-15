//! The benchmark's views beside the overview: the runs list, the run-to-run diff, the Judge page and
//! the Tools page.
//! Each is one URL with the overview's three answers — the document, `#app`, or a named region.

use axum::extract::{Query, State};
use axum::http::HeaderMap;
use axum::response::Response;

use super::data::Reader;
use super::params::Params;
use super::respond::{failure, respond, whole};
use super::{diff, hx_target, judge_page, runs, tools};
use crate::state::AppState;

pub(crate) async fn runs(
    State(st): State<AppState>,
    headers: HeaderMap,
    Query(p): Query<Params>,
) -> Response {
    let target = hx_target(&headers);
    let retry = p.href_at("/ui/runs");
    let reader = match Reader::open(&st, &headers).await {
        Ok(r) => r,
        Err(e) => return failure(e, &retry, target),
    };
    let rendered = match target {
        // The list re-reads itself every 5 s while a run is unfinished.
        Some("runs") => runs::region(&reader, &p).await,
        _ => runs::page(&reader, &p)
            .await
            .map(|(title, m)| whole(target, &title, m)),
    };
    respond(rendered, &retry, target)
}

pub(crate) async fn diff(
    State(st): State<AppState>,
    headers: HeaderMap,
    Query(p): Query<Params>,
) -> Response {
    let target = hx_target(&headers);
    let retry = p.href_at("/ui/diff");
    let reader = match Reader::open(&st, &headers).await {
        Ok(r) => r,
        Err(e) => return failure(e, &retry, target),
    };
    let rendered = match target {
        Some("diff-cases") => diff::cases_region(&reader, &p).await,
        Some(t) if t.starts_with("dcase-body-") => diff::case_region(&reader, &p, t).await,
        _ => diff::page(&reader, &p)
            .await
            .map(|(title, m)| whole(target, &title, m)),
    };
    respond(rendered, &retry, target)
}

pub(crate) async fn judge(
    State(st): State<AppState>,
    headers: HeaderMap,
    Query(p): Query<Params>,
) -> Response {
    let target = hx_target(&headers);
    let retry = p.href_at("/ui/judge");
    let reader = match Reader::open(&st, &headers).await {
        Ok(r) => r,
        Err(e) => return failure(e, &retry, target),
    };
    let rendered = judge_page::page(&reader, &p)
        .await
        .map(|(title, m)| whole(target, &title, m));
    respond(rendered, &retry, target)
}

pub(crate) async fn tools(
    State(st): State<AppState>,
    headers: HeaderMap,
    Query(p): Query<Params>,
) -> Response {
    let target = hx_target(&headers);
    let retry = p.href_at("/ui/tools");
    let reader = match Reader::open(&st, &headers).await {
        Ok(r) => r,
        Err(e) => return failure(e, &retry, target),
    };
    let rendered = tools::page(&reader, &p)
        .await
        .map(|(title, m)| whole(target, &title, m));
    respond(rendered, &retry, target)
}
