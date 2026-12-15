//! The local web viewer: server-rendered HTML (maud) over the same handlers the JSON API serves,
//! with htmx swapping fragments in place. No client build, no `/v1` endpoint of its own.
//!
//! `/ui/` answers three ways from one URL, chosen by htmx's `HX-Target` header: the whole document
//! (a plain navigation, or no JavaScript), `#app` (a switch, or the enforced-mode bootstrap once a
//! key is in sessionStorage), or one region (`#matrix` on a sort, `#drill` on a row click). The
//! benchmark's other views — `/ui/runs`, `/ui/diff`, `/ui/judge`, `/ui/tools` (see `pages`) — answer
//! the same way.

mod answer;
mod assets;
mod case_view;
mod cells;
mod charts;
mod data;
mod diff;
mod diff_cases;
mod diff_pick;
mod diff_view;
mod drill;
mod drill_view;
mod fmt;
mod icons;
mod judge_baseline;
mod judge_chart;
mod judge_context;
mod judge_load;
mod judge_page;
mod judge_page_view;
mod judge_view;
mod layout;
mod matrix_view;
mod model;
mod overview;
mod overview_view;
mod pages;
mod params;
mod respond;
mod runs;
mod runs_view;
mod sort;
mod states;
mod status;
mod tabs;
mod tools;
mod tools_view;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_context;
#[cfg(test)]
mod tests_corrected;
#[cfg(test)]
mod tests_pages;
#[cfg(test)]
mod tests_repeat;
#[cfg(test)]
mod tests_tools;

use axum::extract::{Query, State};
use axum::http::HeaderMap;
use axum::response::{Redirect, Response};
use axum::routing::get;
use axum::Router;
use maud::Html;

use crate::state::AppState;
use data::{Reader, UiError, UiResult};
use layout::Viewer;
use overview::Loaded;
use params::Params;
use respond::{failure, respond, whole};
use tabs::Page;

pub(crate) fn router(state: AppState) -> Router {
    Router::new()
        .route("/", get(|| async { Redirect::temporary("/ui/") }))
        .route("/ui", get(|| async { Redirect::permanent("/ui/") }))
        .route("/ui/", get(page))
        .route("/ui/runs", get(pages::runs))
        .route("/ui/diff", get(pages::diff))
        .route("/ui/judge", get(pages::judge))
        .route("/ui/tools", get(pages::tools))
        .route("/ui/assets/{name}", get(assets::serve))
        .with_state(state)
}

pub(crate) fn hx_target(h: &HeaderMap) -> Option<&str> {
    h.get("hx-target").and_then(|v| v.to_str().ok())
}

async fn page(State(st): State<AppState>, headers: HeaderMap, Query(p): Query<Params>) -> Response {
    let target = hx_target(&headers);
    let retry = p.href();
    let reader = match Reader::open(&st, &headers).await {
        Ok(r) => r,
        Err(e) => return failure(e, &retry, target),
    };
    let rendered = match target {
        Some("drill") => drill_region(&reader, &p).await,
        Some(t) if t.starts_with("case-body-") => case_region(&reader, &p, t).await,
        Some("matrix") => matrix_region(&reader, &p).await,
        _ => app(&reader, &p)
            .await
            .map(|(title, m)| whole(target, &title, m)),
    };
    respond(rendered, &retry, target)
}

async fn app(r: &Reader, p: &Params) -> UiResult<(String, Html)> {
    let sort = p.sort();
    let viewer = Viewer::Reader(&r.principal);
    match overview::load(r, &p.pick(), &sort).await? {
        Loaded::Empty { index, project } => Ok(respond::empty_app(
            &index,
            project.as_deref(),
            viewer,
            Page::Overview,
        )),
        Loaded::Ready(o) => {
            let drill = match p.run() {
                Some(run) => Some(drill::load(r, &o.bench.id, run, p.filter()).await?),
                None => None,
            };
            let body = overview_view::render(&o, p, &sort, drill.as_ref());
            let chrome = overview_view::chrome(&o, viewer);
            Ok((o.bench.name.clone(), layout::app(&chrome, body)))
        }
    }
}

async fn drill_region(r: &Reader, p: &Params) -> UiResult<Html> {
    let (Some(bench), Some(run)) = (p.pick().benchmark, p.run()) else {
        return Ok(drill_view::placeholder());
    };
    let d = drill::load(r, &bench, run, p.filter()).await?;
    Ok(drill_view::render(&d, p))
}

async fn case_region(r: &Reader, p: &Params, target: &str) -> UiResult<Html> {
    let idx: Option<u32> = target.trim_start_matches("case-body-").parse().ok();
    let (Some(bench), Some(run), Some(idx)) = (p.pick().benchmark, p.run(), idx) else {
        return Err(UiError::NotFound("no such case".into()));
    };
    let d = drill::load(r, &bench, run, drill::Filter::All).await?;
    d.cases
        .iter()
        .find(|c| c.score.case_index == Some(idx))
        .map(case_view::body)
        .ok_or_else(|| UiError::NotFound(format!("case #{idx} not found in this run")))
}

async fn matrix_region(r: &Reader, p: &Params) -> UiResult<Html> {
    let sort = p.sort();
    match overview::load(r, &p.pick(), &sort).await? {
        Loaded::Ready(o) => Ok(overview_view::matrix(&o, p, &sort)),
        Loaded::Empty { project, .. } => Ok(states::empty(project.as_deref())),
    }
}
