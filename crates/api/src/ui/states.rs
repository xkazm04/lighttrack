//! The pages that are not the overview: nothing seeded yet, a key needed, a key refused, an error.
//! Each one says what happened and the one thing that fixes it.

use maud::{html, Html};

use super::icons;

/// Nothing to show. `project` names a project that exists but has no benchmark.
pub(crate) fn empty(project: Option<&str>) -> Html {
    html! {
        section .state .state-empty aria-labelledby="state-title" {
            div .state-art aria-hidden="true" { (empty_art()) }
            h1 #state-title {
                @if let Some(p) = project { "No benchmarks in " code { (p) } " yet" }
                @else { "No benchmarks yet" }
            }
            p .state-lede {
                "LightTrack shows the latest benchmark you can read here: a model matrix, the "
                "judge's calibration, and every case. Seed a recorded one — no model spend — with:"
            }
            (command("lt demo"))
            p .muted .state-foot {
                "Run it beside this server (it reads " code { "LIGHTTRACK_URL" } " or "
                code { "--base" } "), then reload. Your own: "
                code { "lt-runner bench --benchmark <id>" } "."
            }
        }
    }
}

pub(crate) fn command(cmd: &str) -> Html {
    html! {
        div .cmd {
            span .cmd-prompt aria-hidden="true" { "$" }
            code .cmd-text { (cmd) }
            button .btn.btn-icon type="button" data-copy=(cmd) aria-label=(format!("Copy “{cmd}”")) hidden {
                (icons::copy())
                span .copied aria-live="polite" {}
            }
        }
    }
}

/// The key prompt, inline: the no-JavaScript path and the first paint of an enforced server.
/// `reason` is the server's word on a key it refused.
pub(crate) fn need_key(reason: Option<&str>) -> Html {
    html! {
        section .state .state-key aria-labelledby="state-title" {
            div .state-icon aria-hidden="true" { (icons::key()) }
            h1 #state-title { "A read key is needed" }
            @if let Some(r) = reason {
                p .notice .notice-crit role="alert" { (icons::warn()) span { (r) } }
            }
            p .state-lede {
                "This LightTrack enforces API keys. Paste a project key with the "
                code { "read" } " scope; it stays in this tab's sessionStorage and is sent as "
                code { "Authorization: Bearer" } "."
            }
            button .btn.btn-primary type="button" data-open-key { (icons::key()) "Enter key" }
            noscript {
                p .muted { "Without JavaScript the page cannot attach a key to its requests; use "
                    code { "lt" } " or the MCP server instead." }
            }
        }
        (skeleton())
    }
}

pub(crate) fn denied(msg: &str) -> Html {
    html! {
        section .state .state-denied aria-labelledby="state-title" {
            div .state-icon .crit aria-hidden="true" { (icons::shield_x()) }
            h1 #state-title { "This key cannot read that" }
            p .notice .notice-crit role="alert" { span { (msg) } }
            p .state-lede { "A project key reads only its own project. Use a key for the project, or open the latest benchmark this key can see." }
            div .state-actions {
                a .btn href="/ui/" { "Open what this key can see" }
                button .btn.btn-ghost type="button" data-open-key { (icons::key()) "Use another key" }
            }
        }
    }
}

pub(crate) fn not_found(msg: &str) -> Html {
    html! {
        section .state aria-labelledby="state-title" {
            div .state-icon aria-hidden="true" { (icons::info()) }
            h1 #state-title { "Not found" }
            p .state-lede { (msg) }
            a .btn href="/ui/" { (icons::arrow_right()) "Latest benchmark" }
        }
    }
}

pub(crate) fn failed(msg: &str, retry: &str) -> Html {
    html! {
        section .state .state-error aria-labelledby="state-title" {
            div .state-icon .crit aria-hidden="true" { (icons::warn()) }
            h1 #state-title { "The API could not answer" }
            p .state-lede { "The page reads through the same handlers as " code { "/v1" } ", and one of them failed:" }
            pre .errbox role="alert" { (msg) }
            div .state-actions {
                a .btn.btn-primary href=(retry) { "Retry" }
                a .btn.btn-ghost href="/health" { "Server health" }
            }
        }
    }
}

/// The overview's silhouette, so the first paint of a locked page has the layout it will fill and
/// nothing jumps when the data arrives.
pub(crate) fn skeleton() -> Html {
    html! {
        div .skel-page aria-hidden="true" {
            div .skel .skel-h1 {}
            div .skel .skel-meta {}
            div .skel-grid {
                div .card .skel-card .skel-judge {
                    div .skel .skel-badge {}
                    div .skel .skel-gauge {}
                }
                div .card .skel-card {
                    @for _ in 0..5 { div .skel .skel-row {} }
                }
            }
        }
    }
}

fn empty_art() -> Html {
    html! {
        svg viewBox="0 0 120 72" width="120" height="72" {
            rect class="art-card" x="4" y="8" width="112" height="56" rx="10" {}
            @for (i, w) in [64.0_f64, 44.0, 80.0, 30.0].iter().enumerate() {
                rect class="art-track" x="18" y=(18 + i * 11) width="84" height="5" rx="2.5" {}
                rect class="art-bar" x="18" y=(18 + i * 11) width=(w) height="5" rx="2.5" {}
            }
        }
    }
}
