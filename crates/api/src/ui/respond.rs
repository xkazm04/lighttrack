//! How every viewer page answers: the whole document, `#app` for an in-place switch, or one region,
//! and the states (key needed, refused, not found, failed) in the same three shapes.

use axum::http::{HeaderValue, StatusCode};
use axum::response::Response;
use maud::{html, Html};

use super::assets;
use super::data::{UiError, UiResult};
use super::layout::{self, Chrome, Viewer};
use super::overview::ProjectEntry;
use super::states;
use super::tabs::Page;

/// A rendered page, shaped for who asked: `#app` for an htmx switch (htmx lifts the `<title>` out
/// of a swapped fragment, so the tab is renamed too), the whole document for anything else.
pub(crate) fn whole(target: Option<&str>, title: &str, app: Html) -> Html {
    match target {
        Some("app") => html! { title { (title) " · LightTrack" } (app) },
        _ => layout::document(title, false, app),
    }
}

pub(crate) fn respond(rendered: UiResult<Html>, retry: &str, target: Option<&str>) -> Response {
    match rendered {
        Ok(m) => assets::html(StatusCode::OK, m),
        Err(e) => failure(e, retry, target),
    }
}

/// Nothing to show: no project, or a project with no benchmark.
pub(crate) fn empty_app(
    index: &[ProjectEntry],
    project: Option<&str>,
    viewer: Viewer,
    page: Page,
) -> (String, Html) {
    let chrome = Chrome {
        index,
        current: None,
        viewer,
        page,
    };
    let body = states::empty(project);
    ("No benchmarks".into(), layout::app(&chrome, body))
}

/// A page that could not render. A whole-document request gets the full chrome around the state;
/// an htmx region request gets the state swapped into `#main` (htmx does not swap 4xx bodies, so a
/// fragment answers 200 and retargets) — except a missing key, which answers 401 so the page's
/// script opens the key dialog instead of replacing what is on screen.
pub(crate) fn failure(e: UiError, retry: &str, target: Option<&str>) -> Response {
    let (status, body) = match &e {
        UiError::NeedKey(reason) => (
            StatusCode::UNAUTHORIZED,
            states::need_key(reason.as_deref()),
        ),
        UiError::Denied(m) => (StatusCode::FORBIDDEN, states::denied(m)),
        UiError::NotFound(m) => (StatusCode::NOT_FOUND, states::not_found(m)),
        UiError::Failed(m) => {
            tracing::warn!(error = %m, "viewer page failed");
            (StatusCode::INTERNAL_SERVER_ERROR, states::failed(m, retry))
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
        page: Page::Overview,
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
