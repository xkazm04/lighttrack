//! What the rubric told the judge, on an opened case: the context it read besides the case itself,
//! and whether the case's expected answer was kept from it.
//!
//! The context is folded by default. It is the same text on every case of a run, and often kilobytes long; what
//! a reader needs at a glance is that the verdict was reached with reference material, and how
//! much of it, not the material pushed between the input and the judge's reasoning.

use std::sync::Arc;

use maud::{html, Html};
use serde_json::Value;

/// The parts of a cited rubric that decide what its judge was shown.
#[derive(Debug, Clone, Default)]
pub(crate) struct JudgeSetup {
    pub(crate) context: Option<Arc<str>>,
    pub(crate) expected_hidden: bool,
}

impl JudgeSetup {
    /// Read off the rubric's JSON view.
    pub(crate) fn of(rubric: &Value) -> Self {
        JudgeSetup {
            context: rubric.get("context").and_then(Value::as_str).map(Arc::from),
            expected_hidden: rubric.get("hide_expected").and_then(Value::as_bool) == Some(true),
        }
    }

    /// The line the judge's column opens with when its rubric hides the expected answer: a reader
    /// who can see that answer must not assume the judge could.
    pub(crate) fn note(&self) -> Html {
        html! {
            @if self.expected_hidden {
                p .muted .judge-blind { "Expected answer hidden from the judge" }
            }
        }
    }
}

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
    fn the_note_appears_only_when_the_rubric_hides_the_expected_answer() {
        let of = |v: Value| JudgeSetup::of(&v).note().into_string();
        assert!(of(serde_json::json!({ "hide_expected": true })).contains("hidden from the judge"));
        assert_eq!(of(serde_json::json!({ "hide_expected": false })), "");
        assert_eq!(of(Value::Null), "", "a rubric that is gone says nothing");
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
