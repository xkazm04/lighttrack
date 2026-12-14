//! The local web viewer: server-rendered HTML (maud) over the same handlers the JSON API serves,
//! with htmx swapping fragments in place. No client build, no `/v1` endpoint of its own.
//!
//! `/ui/` answers three ways from one URL, chosen by htmx's `HX-Target` header: the whole document
//! (a plain navigation, or no JavaScript), `#app` (a switch, or the enforced-mode bootstrap once a
//! key is in sessionStorage), or one region (`#matrix` on a sort, `#drill` on a row click).

mod assets;
mod case_view;
mod cells;
mod charts;
mod data;
mod drill;
mod drill_view;
mod fmt;
mod icons;
mod judge_view;
mod layout;
mod matrix_view;
mod model;
mod overview;
mod overview_view;
mod params;
mod sort;
mod states;

#[cfg(test)]
mod tests;

use axum::extract::{Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{Redirect, Response};
use axum::routing::get;
use axum::Router;
use maud::Html;

use crate::state::AppState;
use data::{Reader, UiError, UiResult};
use layout::{Chrome, Viewer};
use overview::Loaded;
use params::Params;

pub(crate) fn router(state: AppState) -> Router {
    Router::new()
        .route("/", get(|| async { Redirect::temporary("/ui/") }))
        .route("/ui", get(|| async { Redirect::permanent("/ui/") }))
        .route("/ui/", get(page))
        .route("/ui/assets/{name}", get(assets::serve))
        .with_state(state)
}

fn hx_target(h: &HeaderMap) -> Option<&str> {
    h.get("hx-target").and_then(|v| v.to_str().ok())
}

async fn page(State(st): State<AppState>, headers: HeaderMap, Query(p): Query<Params>) -> Response {
    let target = hx_target(&headers);
    let reader = match Reader::open(&st, &headers).await {
        Ok(r) => r,
        Err(e) => return failure(e, &p, target),
    };
    let rendered = match target {
        Some("drill") => drill_region(&reader, &p).await,
        Some(t) if t.starts_with("case-body-") => case_region(&reader, &p, t).await,
        Some("matrix") => matrix_region(&reader, &p).await,
        // htmx lifts a `<title>` out of a swapped fragment, so a switch renames the tab too.
        Some("app") => app(&reader, &p)
            .await
            .map(|(title, m)| maud::html! { title { (title) " · LightTrack" } (m) }),
        _ => app(&reader, &p)
            .await
            .map(|(title, m)| layout::document(&title, false, m)),
    };
    match rendered {
        Ok(m) => assets::html(StatusCode::OK, m),
        Err(e) => failure(e, &p, target),
    }
}

async fn app(r: &Reader, p: &Params) -> UiResult<(String, Html)> {
    let sort = p.sort();
    let viewer = Viewer::Reader(&r.principal);
    match overview::load(r, &p.pick(), &sort).await? {
        Loaded::Empty { index, project } => {
            let chrome = Chrome {
                index: &index,
                current: None,
                viewer,
            };
            let body = states::empty(project.as_deref());
            Ok(("No benchmarks".into(), layout::app(&chrome, body)))
        }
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

/// A page that could not render. A whole-document request gets the full chrome around the state;
/// an htmx region request gets the state swapped into `#main` (htmx does not swap 4xx bodies, so a
/// fragment answers 200 and retargets) — except a missing key, which answers 401 so the page's
/// script opens the key dialog instead of replacing what is on screen.
fn failure(e: UiError, p: &Params, target: Option<&str>) -> Response {
    let (status, body) = match &e {
        UiError::NeedKey(reason) => (
            StatusCode::UNAUTHORIZED,
            states::need_key(reason.as_deref()),
        ),
        UiError::Denied(m) => (StatusCode::FORBIDDEN, states::denied(m)),
        UiError::NotFound(m) => (StatusCode::NOT_FOUND, states::not_found(m)),
        UiError::Failed(m) => {
            tracing::warn!(error = %m, "viewer page failed");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                states::failed(m, &p.href()),
            )
        }
    };
    let locked = matches!(e, UiError::NeedKey(_));
    let viewer = if locked {
        Viewer::Locked
    } else {
        Viewer::Unstated
    };
    let chrome = Chrome {
        index: &[],
        current: None,
        viewer,
    };
    match target {
        None => assets::html(
            status,
            layout::document("LightTrack", locked, layout::app(&chrome, body)),
        ),
        Some(_) if locked => assets::html(status, body),
        Some(t) => {
            let markup = if t == "app" {
                layout::app(&chrome, body)
            } else {
                body
            };
            let mut resp = assets::html(StatusCode::OK, markup);
            if t != "app" {
                let h = resp.headers_mut();
                h.insert("hx-retarget", HeaderValue::from_static("#main"));
                h.insert("hx-reswap", HeaderValue::from_static("innerHTML"));
            }
            resp
        }
    }
}
