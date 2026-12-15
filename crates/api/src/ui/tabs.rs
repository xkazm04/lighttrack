//! The benchmark's views as tabs (Overview, Runs, Judge, Tools; the diff lives under Runs), and the
//! theme toggle. Both are plain links and buttons: the tabs navigate without JavaScript, and the
//! toggle, which only JavaScript can honour, stays hidden until a script unhides it.

use maud::{html, Html};

use super::icons;
use super::layout::nav;
use super::params::Params;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Page {
    Overview,
    Runs,
    Diff,
    Judge,
    Tools,
}

impl Page {
    /// Where the switcher lands when the benchmark changes: the same view of the other one. A
    /// diff names two runs of the old benchmark, so it lands on the new one's runs list.
    pub(crate) fn home(self) -> &'static str {
        match self {
            Page::Overview => "/ui/",
            Page::Runs | Page::Diff => "/ui/runs",
            Page::Judge => "/ui/judge",
            Page::Tools => "/ui/tools",
        }
    }
}

pub(crate) fn render(page: Page, project: &str, bench: &str) -> Html {
    let base = Params::for_bench(project, bench);
    let tabs = [
        (Page::Overview, "Overview", "/ui/"),
        (Page::Runs, "Runs", "/ui/runs"),
        (Page::Judge, "Judge", "/ui/judge"),
        (Page::Tools, "Tools", "/ui/tools"),
    ];
    html! {
        nav .ptabs aria-label="Benchmark views" {
            div .ptabs-in {
                @for (p, label, path) in tabs {
                    @let on = p == page || (p == Page::Runs && page == Page::Diff);
                    @let class = if on { "ptab is-on" } else { "ptab" };
                    @let current = if p == page { "page" } else if on { "true" } else { "false" };
                    (nav_current(&base.href_at(path), class, current, html! { (label) }))
                }
                @if page == Page::Diff {
                    span .ptab-crumb aria-hidden="true" { "›" }
                    span .ptab .is-on .is-leaf aria-current="page" { "Diff" }
                }
            }
        }
    }
}

fn nav_current(href: &str, class: &str, current: &str, body: Html) -> Html {
    if current == "false" {
        return nav(href, class, body);
    }
    html! {
        a class=(class) href=(href) hx-get=(href) hx-target="#app" hx-swap="outerHTML"
            hx-push-url="true" aria-current=(current) { (body) }
    }
}

/// System → light → dark. The label shown is picked by CSS from `<html data-theme>`, which the head
/// script sets before first paint, so a swapped top bar never shows a stale word.
pub(crate) fn theme_toggle() -> Html {
    html! {
        button .btn.btn-ghost.theme-btn type="button" data-theme-toggle hidden
            title="Theme: system, light or dark (remembered in this browser)" {
            span .th .th-sys { (icons::monitor()) span .btn-label { "System" } }
            span .th .th-light { (icons::sun()) span .btn-label { "Light" } }
            span .th .th-dark { (icons::moon()) span .btn-label { "Dark" } }
        }
    }
}
