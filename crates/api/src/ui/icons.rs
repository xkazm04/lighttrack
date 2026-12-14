//! Inline SVG icons, drawn here (no icon font, no sprite request). Every icon is decorative
//! (`aria-hidden`): the word beside it carries the meaning, so status never rests on a glyph or a
//! colour alone.

use maud::{html, Html};

fn icon(class: &str, body: &str) -> Html {
    html! {
        svg class=(format!("ic {class}")) viewBox="0 0 16 16" width="16" height="16" aria-hidden="true"
            focusable="false" fill="none" stroke="currentColor" stroke-width="1.6"
            stroke-linecap="round" stroke-linejoin="round" {
            (Html::from_already_escaped(body.to_string()))
        }
    }
}

const SHIELD: &str = r#"<path d="M8 1.8l5 1.9v4.1c0 3.1-2.1 5.4-5 6.4-2.9-1-5-3.3-5-6.4V3.7z"/>"#;

pub(crate) fn check() -> Html {
    icon("ic-check", r#"<path d="M3.5 8.5l3 3 6-7"/>"#)
}
pub(crate) fn cross() -> Html {
    icon("ic-x", r#"<path d="M4.5 4.5l7 7M11.5 4.5l-7 7"/>"#)
}
pub(crate) fn chevron() -> Html {
    icon("ic-chev", r#"<path d="M4.5 6.5L8 10l3.5-3.5"/>"#)
}
pub(crate) fn arrow_up() -> Html {
    icon("ic-sort", r#"<path d="M8 12.5v-9M4.5 7L8 3.5 11.5 7"/>"#)
}
pub(crate) fn arrow_down() -> Html {
    icon("ic-sort", r#"<path d="M8 3.5v9M4.5 9L8 12.5 11.5 9"/>"#)
}
pub(crate) fn sort_idle() -> Html {
    icon(
        "ic-sort ic-idle",
        r#"<path d="M5 6l3-3 3 3M5 10l3 3 3-3"/>"#,
    )
}
pub(crate) fn key() -> Html {
    icon(
        "ic-key",
        r#"<circle cx="5.5" cy="10.5" r="2.7"/><path d="M7.4 8.6L13.2 2.8M11 5l1.7 1.7M12.6 3.4l1.3 1.3"/>"#,
    )
}
pub(crate) fn warn() -> Html {
    icon(
        "ic-warn",
        r#"<path d="M8 2.3l6 10.9H2z"/><path d="M8 6.6v3"/><circle cx="8" cy="11.4" r=".4" fill="currentColor"/>"#,
    )
}
pub(crate) fn info() -> Html {
    icon(
        "ic-info",
        r#"<circle cx="8" cy="8" r="6.2"/><path d="M8 7.3v3.6"/><circle cx="8" cy="5" r=".4" fill="currentColor"/>"#,
    )
}
pub(crate) fn copy() -> Html {
    icon(
        "ic-copy",
        r#"<rect x="5.5" y="5.5" width="8" height="8" rx="1.6"/><path d="M10.5 3.2A1.6 1.6 0 0 0 9 2.5H4.1a1.6 1.6 0 0 0-1.6 1.6V9a1.6 1.6 0 0 0 .7 1.4"/>"#,
    )
}
pub(crate) fn close() -> Html {
    icon("ic-close", r#"<path d="M4.5 4.5l7 7M11.5 4.5l-7 7"/>"#)
}
pub(crate) fn arrow_right() -> Html {
    icon("ic-arrow", r#"<path d="M3 8h10M9 4l4 4-4 4"/>"#)
}
pub(crate) fn person() -> Html {
    icon(
        "ic-person",
        r#"<circle cx="8" cy="5.4" r="2.6"/><path d="M3 13.6c.7-2.4 2.7-3.8 5-3.8s4.3 1.4 5 3.8"/>"#,
    )
}
pub(crate) fn gavel() -> Html {
    icon(
        "ic-judge",
        r#"<path d="M9.5 2.5l4 4M8 4l4 4M6.5 5.5l3 3M8.3 7.3L3 12.6"/><path d="M2 14h6"/>"#,
    )
}

pub(crate) fn shield_check() -> Html {
    icon(
        "ic-shield",
        &format!(r#"{SHIELD}<path d="M5.7 8.1l1.6 1.6 3-3.3"/>"#),
    )
}
pub(crate) fn shield_x() -> Html {
    icon(
        "ic-shield",
        &format!(r#"{SHIELD}<path d="M6.3 6.3l3.4 3.4M9.7 6.3l-3.4 3.4"/>"#),
    )
}
pub(crate) fn shield_unknown() -> Html {
    icon(
        "ic-shield",
        &format!(
            r#"{SHIELD}<path d="M6.6 6.4a1.5 1.5 0 1 1 2 1.4c-.4.2-.6.5-.6.9v.2"/><circle cx="8" cy="10.6" r=".4" fill="currentColor"/>"#
        ),
    )
}

pub(crate) fn sun() -> Html {
    icon(
        "ic-sun",
        r#"<circle cx="8" cy="8" r="2.8"/><path d="M8 1.5v1.6M8 12.9v1.6M1.5 8h1.6M12.9 8h1.6M3.4 3.4l1.1 1.1M11.5 11.5l1.1 1.1M3.4 12.6l1.1-1.1M11.5 4.5l1.1-1.1"/>"#,
    )
}
pub(crate) fn moon() -> Html {
    icon(
        "ic-moon",
        r#"<path d="M13.2 9.6A5.6 5.6 0 0 1 6.4 2.8a5.6 5.6 0 1 0 6.8 6.8z"/>"#,
    )
}
pub(crate) fn monitor() -> Html {
    icon(
        "ic-monitor",
        r#"<rect x="2" y="2.8" width="12" height="8.4" rx="1.4"/><path d="M5.5 14h5M8 11.2V14"/>"#,
    )
}
/// Two runs side by side: the compare action.
pub(crate) fn compare() -> Html {
    icon(
        "ic-compare",
        r#"<path d="M5 2.5v11M11 2.5v11M2.5 5.5L5 3l2.5 2.5M8.5 10.5L11 13l2.5-2.5"/>"#,
    )
}

/// The product mark: a beam crossing a track. Drawn, not loaded, so the first paint has it.
pub(crate) fn logo() -> Html {
    html! {
        svg class="logo" viewBox="0 0 24 24" width="22" height="22" aria-hidden="true" focusable="false" {
            rect class="logo-bg" x="1" y="1" width="22" height="22" rx="6" {}
            path class="logo-beam" d="M6 16.5L12 6l6 10.5" fill="none" stroke-width="2"
                stroke-linecap="round" stroke-linejoin="round" {}
            circle class="logo-dot" cx="12" cy="13.2" r="1.8" {}
        }
    }
}
