//! The rubric's judge context on an opened case: what the judge read besides the case itself.
//!
//! Folded by default. It is the same text on every case of a run, and often kilobytes long; what
//! a reader needs at a glance is that the verdict was reached with reference material, and how
//! much of it, not the material pushed between the input and the judge's reasoning.

use maud::{html, Html};

/// `Judge context · N KB` over the text, or nothing when the rubric carries none. The text is
/// operator-authored but rendered through maud like any other string, so it is escaped.
pub(crate) fn panel(context: Option<&str>) -> Html {
    let Some(text) = context.filter(|c| !c.trim().is_empty()) else {
        return html! {};
    };
    html! {
        section .panel .judge-context {
            details {
                summary { "Judge context · " span .num { (kb(text.len())) } }
                pre .text { (text) }
            }
        }
    }
}

/// Size in KB to one decimal, never reading `0.0` for a context that exists.
fn kb(bytes: usize) -> String {
    format!("{:.1} KB", (bytes as f64 / 1024.0).max(0.1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn absent_or_blank_renders_nothing() {
        assert_eq!(panel(None).into_string(), "");
        assert_eq!(panel(Some("  \n")).into_string(), "");
    }

    #[test]
    fn the_size_is_shown_and_the_text_is_escaped() {
        let html = panel(Some("<script>alert(1)</script>")).into_string();
        assert!(html.contains("Judge context · "), "{html}");
        assert!(html.contains("0.1 KB"), "{html}");
        assert!(html.contains("&lt;script&gt;"), "{html}");
        assert!(!html.contains("<script>"), "{html}");
        assert_eq!(kb(3 * 1024), "3.0 KB");
    }
}
