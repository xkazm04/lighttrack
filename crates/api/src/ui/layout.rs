//! The document shell and the chrome around every view: the top bar with the project/benchmark
//! switcher and who the page is reading as, the footer, and the key dialog.

use lighttrack_core::time::Timestamp;
use maud::{html, Html, DOCTYPE};

use super::assets;
use super::fmt;
use super::icons;
use super::overview::ProjectEntry;
use super::params::Params;
use super::tabs::{self, Page};
use crate::auth::Principal;

/// Who the page reads as, as the top bar names it.
pub(crate) enum Viewer<'a> {
    Reader(&'a Principal),
    /// No key yet (enforced mode) or a key that was refused.
    Locked,
    /// An error page rendered before the reader was known: say nothing rather than guess.
    Unstated,
}

pub(crate) struct Chrome<'a> {
    pub(crate) index: &'a [ProjectEntry],
    /// (project, benchmark id, benchmark name) when one is on screen.
    pub(crate) current: Option<(&'a str, &'a str, &'a str)>,
    pub(crate) viewer: Viewer<'a>,
    /// Which of the benchmark's views is on screen: its tab is marked, and the switcher keeps it.
    pub(crate) page: Page,
}

/// A link that works as a plain navigation and, with htmx, swaps only `#app` in place.
pub(crate) fn nav(href: &str, class: &str, body: Html) -> Html {
    html! {
        a class=(class) href=(href) hx-get=(href) hx-target="#app" hx-swap="outerHTML"
            hx-push-url="true" { (body) }
    }
}

pub(crate) fn document(title: &str, locked: bool, app: Html) -> Html {
    html! {
        (DOCTYPE)
        html lang="en" {
            head {
                meta charset="utf-8";
                meta name="viewport" content="width=device-width, initial-scale=1";
                meta name="color-scheme" content="light dark";
                // htmx must not inject its indicator <style> (the CSP refuses inline styles), must
                // never eval, and must not snapshot rendered pages into localStorage.
                meta name="htmx-config" content=r#"{"includeIndicatorStyles":false,"allowEval":false,"allowScriptTags":false,"selfRequestsOnly":true,"historyCacheSize":0,"refreshOnHistoryMiss":true}"#;
                title { (title) " · LightTrack" }
                // Blocking on purpose: it sets the remembered theme before the first paint, so a dark
                // page never flashes light. It is three lines and never touches the DOM beyond <html>.
                script src=(assets::href("theme.js")) {}
                link rel="icon" href=(assets::href("favicon.svg")) type="image/svg+xml";
                link rel="stylesheet" href=(assets::href("ui.css"));
                script src=(assets::href("htmx.min.js")) defer {}
                script src=(assets::href("ui.js")) defer {}
            }
            body data-auth=(if locked { "need" } else { "ok" }) hx-indicator="#progress" {
                div #progress .progress aria-hidden="true" { div .progress-bar {} }
                a .skip href="#main" { "Skip to content" }
                (app)
                (key_dialog())
            }
        }
    }
}

pub(crate) fn app(chrome: &Chrome, main: Html) -> Html {
    html! {
        div #app {
            (topbar(chrome))
            @if let Some((project, bench, _)) = chrome.current {
                (tabs::render(chrome.page, project, bench))
            }
            main #main tabindex="-1" { (main) }
            footer .foot {
                span { "LightTrack " (env!("CARGO_PKG_VERSION")) }
                span .dot-sep aria-hidden="true" { "·" }
                span { "Read through the same " code { "/v1" } " handlers and key scope as the API" }
                span .dot-sep aria-hidden="true" { "·" }
                span { "Rendered " time datetime=(fmt::iso(Timestamp::now())) { (fmt::when(Timestamp::now())) } }
            }
        }
    }
}

fn topbar(c: &Chrome) -> Html {
    html! {
        header .top {
            (nav("/ui/", "brand", html! { (icons::logo()) span .brand-name { "LightTrack" } }))
            span .crumb-sep aria-hidden="true" { "/" }
            (switcher(c))
            span .grow {}
            (viewer_chip(&c.viewer))
            (tabs::theme_toggle())
            button .btn.btn-ghost type="button" data-open-key aria-haspopup="dialog" {
                (icons::key()) span .btn-label { "API key" }
            }
        }
    }
}

fn switcher(c: &Chrome) -> Html {
    let total: usize = c.index.iter().map(|p| p.benches.len()).sum();
    let now = Timestamp::now();
    html! {
        details .sw data-switcher {
            summary .sw-sum aria-label="Switch project or benchmark" {
                @if let Some((p, _, name)) = c.current {
                    span .sw-proj { (p) }
                    span .sw-slash aria-hidden="true" { "/" }
                    span .sw-bench { (name) }
                } @else {
                    span .sw-bench .muted { "No benchmark selected" }
                }
                (icons::chevron())
            }
            div .sw-pop role="menu" {
                div .sw-head { "Benchmarks" span .count { (total) } }
                @if c.index.is_empty() {
                    p .sw-empty { "No projects visible to this key." }
                }
                @for p in c.index {
                    div .sw-group {
                        div .sw-group-name { (p.id) }
                        @if p.benches.is_empty() {
                            div .sw-empty { "No benchmarks" }
                        }
                        @for b in &p.benches {
                            @let here = c.current.is_some_and(|(_, id, _)| id == b.bench.id);
                            @let href = Params::for_bench(&p.id, &b.bench.id).href_at(c.page.home());
                            a .sw-item.is-current[here] href=(href) hx-get=(href) hx-target="#app"
                                hx-swap="outerHTML" hx-push-url="true" role="menuitem"
                                aria-current=[here.then_some("page")] {
                                span .sw-check { @if here { (icons::check()) } }
                                span .sw-name { (b.bench.name) }
                                span .sw-meta {
                                    (b.runs.len()) " runs · "
                                    time datetime=(fmt::iso(b.last_active())) title=(fmt::when(b.last_active())) {
                                        (fmt::ago(b.last_active(), now))
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

fn viewer_chip(v: &Viewer) -> Html {
    let (class, text, title) = match v {
        Viewer::Reader(Principal::Dev) => (
            "chip chip-warn",
            "Open · dev mode".to_string(),
            "This server runs unauthenticated (loopback). With LIGHTTRACK_AUTH_MODE=enforced the \
             page asks for a read key.",
        ),
        Viewer::Reader(Principal::Admin) => (
            "chip",
            "Admin key".to_string(),
            "Reading with the admin key: every project is visible.",
        ),
        Viewer::Reader(Principal::Project { project_id, .. }) => (
            "chip chip-ok",
            format!("Key · {project_id}"),
            "Reading with a project key: only its own project is visible.",
        ),
        Viewer::Unstated => return html! {},
        Viewer::Locked => (
            "chip chip-locked",
            "No key".to_string(),
            "Enter a read key to load data.",
        ),
    };
    html! { span class=(class) title=(title) { span .chip-dot aria-hidden="true" {} (text) } }
}

fn key_dialog() -> Html {
    html! {
        dialog #keydlg .dlg aria-labelledby="keydlg-title" {
            form #keyform .keyform method="dialog" {
                h2 #keydlg-title { (icons::key()) "Read key" }
                p .muted {
                    "Paste a project key with the " code { "read" } " scope (or the admin key). It is kept in "
                    strong { "this tab's sessionStorage" } " only and sent as "
                    code { "Authorization: Bearer" } " on each request — never in a cookie or the URL."
                }
                p #keymsg .notice .notice-crit .dlg-msg role="alert" {}
                label .field {
                    span { "API key" }
                    input #keyinput type="password" name="key" autocomplete="off" spellcheck="false"
                        placeholder="lt_…" required;
                }
                div .dlg-actions {
                    button .btn.btn-ghost type="button" data-forget-key { "Forget key" }
                    span .grow {}
                    button .btn.btn-ghost type="button" data-close-key { "Cancel" }
                    button .btn.btn-primary type="submit" value="save" { "Use key" }
                }
            }
        }
    }
}
