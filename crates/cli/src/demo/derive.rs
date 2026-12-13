//! What the demo derives from a recorded row: the rendered input the target was shown, the triage
//! it predicted, and the maintainers' verdict on that triage (the human label κ is measured
//! against).

use std::collections::HashMap;

use serde_json::Value;

use super::github::IssueText;
use super::pack::{Item, Pack, Row};

/// The `{kind, sig}` a target predicted.
#[derive(Debug, PartialEq)]
pub(crate) struct Triage {
    pub(crate) kind: String,
    pub(crate) sig: String,
}

/// One seeded (item, target) result with everything derived from it.
pub(crate) struct Cell<'a> {
    pub(crate) row: &'a Row,
    pub(crate) item: &'a Item,
    /// 1-based position of the item in `case.json`.
    pub(crate) case_index: u32,
    pub(crate) input: String,
    pub(crate) label: f64,
    pub(crate) kind_ok: bool,
}

/// Parse a target's answer. A model asked for JSON sometimes wraps it in a fence or a sentence, so
/// the outermost `{…}` is tried when the whole text is not JSON. Anything else is no prediction.
pub(crate) fn parse_output(output: &str) -> Option<Triage> {
    let v: Value = serde_json::from_str(output.trim()).ok().or_else(|| {
        let (a, b) = (output.find('{')?, output.rfind('}')?);
        (a < b)
            .then(|| serde_json::from_str(&output[a..=b]).ok())
            .flatten()
    })?;
    let field = |k: &str| {
        v.get(k)
            .and_then(Value::as_str)
            .map(|s| s.trim().to_string())
    };
    Some(Triage {
        kind: field("kind")?,
        sig: field("sig").unwrap_or_default(),
    })
}

/// The kind matches the maintainers' (trimmed, case-insensitive — the rubric's `kind` check).
pub(crate) fn kind_correct(t: Option<&Triage>, item: &Item) -> bool {
    t.is_some_and(|t| t.kind.eq_ignore_ascii_case(item.kind.trim()))
}

/// The `triage_correct` human label (`cases/README.md`): `1.0` when the kind equals the maintainers'
/// kind AND the sig is one of their sigs, else `0.0`. An unparseable answer is a wrong triage.
pub(crate) fn label_value(t: Option<&Triage>, item: &Item) -> f64 {
    let sig_ok = t.is_some_and(|t| {
        item.sigs
            .iter()
            .any(|s| s.trim().eq_ignore_ascii_case(&t.sig))
    });
    if kind_correct(t, item) && sig_ok {
        1.0
    } else {
        0.0
    }
}

/// Render `case.input_template` for one issue: strip lines matching `strip` (prow commands that
/// would hand the model its answer), THEN cut the body to `max_body_chars` characters — the order
/// `scripts/lab/run_lab.py` `render()` uses, so the demo seeds byte-identical inputs. The template is
/// split on `{body}` first, so a title that happens to contain `{body}` (or a body that contains
/// `{title}`) is inserted verbatim rather than expanded.
pub(crate) fn render_input(
    template: &str,
    text: &IssueText,
    max_body_chars: usize,
    strip: Option<&regex::Regex>,
) -> String {
    let stripped = strip.map_or(std::borrow::Cow::Borrowed(text.body.as_str()), |re| {
        re.replace_all(&text.body, "")
    });
    let body = truncate_chars(&stripped, max_body_chars);
    template
        .split("{body}")
        .map(|part| part.replace("{title}", &text.title))
        .collect::<Vec<_>>()
        .join(body)
}

/// The first `n` characters (never splitting one).
pub(crate) fn truncate_chars(s: &str, n: usize) -> &str {
    match s.char_indices().nth(n) {
        Some((i, _)) => &s[..i],
        None => s,
    }
}

/// Every recorded row whose issue text was fetched, in case order then recording order.
pub(crate) fn cells<'a>(pack: &'a Pack, texts: &HashMap<String, IssueText>) -> Vec<Cell<'a>> {
    let mut out = Vec::new();
    for (i, item) in pack.case.items.iter().enumerate() {
        let Some(text) = texts.get(&item.id) else {
            continue;
        };
        let input = render_input(
            &pack.case.input_template,
            text,
            pack.case.max_body_chars,
            pack.case.strip.as_ref(),
        );
        for row in pack.recording.results.iter().filter(|r| r.item == item.id) {
            let t = parse_output(&row.output);
            out.push(Cell {
                row,
                item,
                case_index: i as u32 + 1,
                input: input.clone(),
                label: label_value(t.as_ref(), item),
                kind_ok: kind_correct(t.as_ref(), item),
            });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::demo::fixture;

    fn item(kind: &str, sigs: &[&str]) -> Item {
        Item {
            id: "1".into(),
            updated_at: String::new(),
            kind: kind.into(),
            sigs: sigs.iter().map(|s| s.to_string()).collect(),
        }
    }

    fn tri(kind: &str, sig: &str) -> Option<Triage> {
        Some(Triage {
            kind: kind.into(),
            sig: sig.into(),
        })
    }

    #[test]
    fn the_label_needs_the_kind_and_one_of_the_sigs() {
        let it = item("bug", &["node", "storage"]);
        assert_eq!(label_value(tri("bug", "node").as_ref(), &it), 1.0);
        assert_eq!(label_value(tri("BUG", "Storage").as_ref(), &it), 1.0);
        assert_eq!(
            label_value(tri("bug", "cli").as_ref(), &it),
            0.0,
            "sig miss"
        );
        assert_eq!(
            label_value(tri("feature", "node").as_ref(), &it),
            0.0,
            "kind miss"
        );
        assert_eq!(label_value(None, &it), 0.0, "no parse is a wrong triage");
        assert!(kind_correct(tri("bug", "cli").as_ref(), &it));
    }

    #[test]
    fn output_parses_bare_fenced_or_not_at_all() {
        assert_eq!(
            parse_output(r#"{"kind":"bug","sig":"node"}"#),
            tri("bug", "node")
        );
        assert_eq!(
            parse_output("```json\n{\"kind\":\"bug\",\"sig\":\"node\"}\n```"),
            tri("bug", "node")
        );
        assert_eq!(parse_output(r#"{"kind":"bug"}"#), tri("bug", ""));
        assert_eq!(parse_output("I think it is a bug"), None);
        assert_eq!(
            parse_output(r#"{"sig":"node"}"#),
            None,
            "no kind, no prediction"
        );
    }

    #[test]
    fn input_renders_the_template_and_cuts_the_body_on_a_char_boundary() {
        let text = IssueText {
            title: "Crash {body}".into(),
            body: "héllo wörld {title}".into(),
        };
        assert_eq!(
            render_input("Title: {title}\n\n{body}", &text, 5, None),
            "Title: Crash {body}\n\nhéllo"
        );
        assert_eq!(
            render_input("{body}", &text, 1000, None),
            "héllo wörld {title}"
        );
        assert_eq!(truncate_chars("ab", 0), "");
    }

    #[test]
    fn prow_command_lines_are_stripped_before_truncation() {
        // The pattern case.json ships; a body line `/kind bug` is the answer key.
        let re = regex::Regex::new(r"(?m)^[ \t]*/[a-z][a-z-]*(?:[ \t].*)?\r?$").unwrap();
        let text = IssueText {
            title: "t".into(),
            body: "/kind bug\r\nsteps\n  /sig node\nsee /path/to/x\n/kind".into(),
        };
        let out = render_input("{body}", &text, 1000, Some(&re));
        assert_eq!(out, "\nsteps\n\nsee /path/to/x\n");
        // Stripped first, so the four freed characters go to real text.
        assert_eq!(render_input("{body}", &text, 6, Some(&re)), "\nsteps");
    }

    #[test]
    fn cells_cover_only_fetched_items_with_their_labels() {
        let pack = fixture::pack();
        let mut texts = HashMap::new();
        for id in ["1000", "3000"] {
            texts.insert(
                id.to_string(),
                IssueText {
                    title: format!("issue {id}"),
                    body: "x".repeat(100),
                },
            );
        }
        let cs = cells(&pack, &texts);
        assert_eq!(cs.len(), 4, "2 fetched items x 2 targets");
        assert!(cs.iter().all(|c| c.item.id != "2000"));
        assert_eq!(cs[0].case_index, 1);
        assert_eq!(cs[2].case_index, 3);
        // max_body_chars = 40 in the fixture.
        assert_eq!(
            cs[0].input,
            format!("Title: issue 1000\n\n{}", "x".repeat(40))
        );
        let labels: Vec<f64> = cs.iter().map(|c| c.label).collect();
        // 1000: opus bug/node ✓, codex bug/storage ✗; 3000: opus kind miss ✗, codex ✓.
        assert_eq!(labels, vec![1.0, 0.0, 0.0, 1.0]);
    }
}
