//! The no-model baseline on the Judge Card: the server's sentence when a rule does as well as the
//! judge, or a quiet line when the judge has beaten the best one. It qualifies the κ above it, so it
//! is never the colour of a verdict.

use lighttrack_core::BaselineStanding;
use maud::{html, Html};

use super::icons;
use crate::baseline_view::BaselineView;

pub(crate) fn line(b: Option<&BaselineView>) -> Html {
    let Some(b) = b else { return html! {} };
    let tip = "The best rule with no model in it, scored on the same labels. It never changes the verdict.";
    match (&b.message, b.standing) {
        (Some(m), _) => html! {
            p .baseline .baseline-warn title=(tip) data-standing=(b.standing.as_str()) {
                (icons::warn()) span { (coded(m)) }
            }
        },
        (None, BaselineStanding::Beaten) => html! {
            p .bias .baseline title=(tip) data-standing=(b.standing.as_str()) {
                "Beats " (coded(&b.measured.rule_text())) " ("
                span .num { (format!("{:.2}", b.measured.kappa)) } ")"
            }
        },
        (None, _) => html! {},
    }
}

/// The sentence with its backticked names set as code.
fn coded(text: &str) -> Html {
    html! {
        @for (i, part) in text.split('`').enumerate() {
            @if i % 2 == 1 { code { (part) } } @else { (part) }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lighttrack_core::RuleBaseline;

    fn view(kappa: f64, judge_kappa: f64, lo: f64, hi: f64) -> BaselineView {
        let measured = RuleBaseline {
            rule: "check:kind".into(),
            kappa,
            judge_kappa,
            lo: Some(lo),
            hi: Some(hi),
            n: 144,
        };
        BaselineView {
            standing: measured.standing(),
            message: measured.message(Some(false)),
            measured,
        }
    }

    #[test]
    fn each_standing_has_its_own_line_and_none_is_red_or_green() {
        let tied = line(Some(&view(0.807, 0.807, -0.1, 0.1))).into_string();
        assert!(tied.contains("data-standing=\"no_better\""), "{tied}");
        assert!(
            tied.contains("No better than a rule: the <code>kind</code> check alone"),
            "{tied}"
        );
        assert!(tied.contains("<code>hide_expected</code>"), "{tied}");

        let close = line(Some(&view(0.536, 0.572, -0.12, 0.18))).into_string();
        assert!(close.contains("data-standing=\"not_shown\""), "{close}");
        assert!(close.contains("Not shown to beat a rule yet"), "{close}");
        for warned in [&tied, &close] {
            assert!(warned.contains("baseline-warn"), "{warned}");
        }

        let beaten = line(Some(&view(0.36, 0.8, 0.2, 0.6))).into_string();
        assert!(beaten.contains("data-standing=\"beaten\""), "{beaten}");
        assert!(
            beaten.contains(
                "Beats the <code>kind</code> check alone (<span class=\"num\">0.36</span>)"
            ),
            "{beaten}"
        );
        assert!(!beaten.contains("baseline-warn"), "{beaten}");
        for html in [tied, close, beaten] {
            assert!(!html.contains("crit") && !html.contains("good"), "{html}");
        }
    }

    #[test]
    fn unmeasured_renders_nothing_and_a_clients_rule_name_is_escaped() {
        assert_eq!(line(None).into_string(), "");
        let mut v = view(0.8, 0.7, -0.3, 0.1);
        v.measured.rule = "<script>x</script>".into();
        v.message = v.measured.message(None);
        assert!(!line(Some(&v)).into_string().contains("<script>"));
    }
}
