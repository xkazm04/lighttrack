//! Which answer a verdict judged, found in the order the evidence is closest to the verdict: the
//! candidate the runner stored on the score itself, then the traced event's output, then the
//! benchmark's inline dataset output. When none holds it, the page says so rather than guessing.

use lighttrack_core::{Benchmark, LlmEvent, Score};
use maud::{html, Html};
use serde_json::Value;

use super::icons;

pub(crate) const NOT_STORED: &str = "Answer not stored for this run.";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Source {
    /// `score.detail.candidate`: exactly what the judge read (capped).
    Candidate,
    Event,
    Dataset,
}

#[derive(Debug)]
pub(crate) struct Answer {
    pub(crate) text: String,
    pub(crate) truncated: bool,
    pub(crate) source: Source,
    /// A stored candidate from a case that generated N > 1 drafts: the score is their mean, the
    /// text is the first judged draw only.
    pub(crate) first_of: Option<u32>,
}

pub(crate) fn resolve(
    score: &Score,
    event: Option<&LlmEvent>,
    dataset_output: Option<&str>,
) -> Option<Answer> {
    let detail = score.detail.as_ref();
    if let Some(c) = detail.and_then(|d| d.candidate.as_ref()) {
        let drafts = detail
            .and_then(|d| d.generation.as_ref())
            .map(|g| g.candidates);
        return Some(Answer {
            text: c.text.clone(),
            truncated: c.truncated,
            source: Source::Candidate,
            first_of: drafts.filter(|n| *n > 1),
        });
    }
    if let Some(out) = event.and_then(|e| e.output.as_ref()) {
        return Some(Answer {
            text: text_of(out),
            truncated: false,
            source: Source::Event,
            first_of: None,
        });
    }
    dataset_output.map(|t| Answer {
        text: t.to_string(),
        truncated: false,
        source: Source::Dataset,
        first_of: None,
    })
}

/// The inline dataset's stored output for a 1-based case index.
pub(crate) fn dataset_output(bench: &Benchmark, case_index: Option<u32>) -> Option<String> {
    let i = usize::try_from(case_index?.checked_sub(1)?).ok()?;
    bench.dataset.get(i)?.output.clone()
}

/// The inline dataset's input for a 1-based case index: the fallback when no event holds it.
pub(crate) fn dataset_input(bench: &Benchmark, case_index: Option<u32>) -> Option<String> {
    let i = usize::try_from(case_index?.checked_sub(1)?).ok()?;
    bench.dataset.get(i).map(|c| c.input.clone())
}

/// The text a stored `input`/`output` holds: a string as itself, a chat message list as its
/// contents, anything else as pretty JSON.
pub(crate) fn text_of(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Array(msgs) if msgs.iter().all(|m| m.get("content").is_some()) => msgs
            .iter()
            .map(|m| {
                let role = m.get("role").and_then(Value::as_str).unwrap_or("message");
                let body = m.get("content").map(text_of).unwrap_or_default();
                format!("[{role}]\n{body}")
            })
            .collect::<Vec<_>>()
            .join("\n\n"),
        other => serde_json::to_string_pretty(other).unwrap_or_default(),
    }
}

/// An answer that is a JSON object (structured output) reads as fields; anything else as text.
pub(crate) fn fields(text: &str) -> Option<Vec<(String, String)>> {
    let v: Value = serde_json::from_str(text.trim()).ok()?;
    let obj = v.as_object()?;
    Some(
        obj.iter()
            .map(|(k, v)| {
                (
                    k.clone(),
                    v.as_str().map_or_else(|| v.to_string(), str::to_string),
                )
            })
            .collect(),
    )
}

/// The answer at a glance, for a summary row.
pub(crate) fn preview(a: Option<&Answer>) -> Html {
    let Some(a) = a else {
        return html! { span .muted .prev { "answer not stored" } };
    };
    match fields(&a.text) {
        Some(fields) => html! {
            span .prev {
                @for (k, v) in fields.iter().filter(|(_, v)| v.len() <= 32).take(3) {
                    span .kvchip { span .muted { (k) } " " (v) }
                }
            }
        },
        None => html! { span .prev .prev-text { (a.text.chars().take(90).collect::<String>()) } },
    }
}

/// The answer in full: fields for a JSON object, preformatted text otherwise, a mark when the
/// stored copy was cut, and the plain sentence when nothing was stored.
pub(crate) fn full(a: Option<&Answer>) -> Html {
    let Some(a) = a else {
        return html! { p .notstored { (icons::info()) (NOT_STORED) } };
    };
    html! {
        @if let Some(n) = a.first_of {
            p .drafts title="The score is the mean over every draft; only the first judged draw is stored" {
                (icons::info()) "first of " (n) " drafts"
            }
        }
        @match fields(&a.text) {
            Some(fields) => {
                dl .answer { @for (k, v) in &fields { dt { (k) } dd { (v) } } }
            }
            None => { pre .text { (a.text) } }
        }
        @if a.truncated {
            p .truncated title="The runner stores at most 8192 characters of an answer" {
                (icons::warn()) "truncated — the stored copy is cut at 8192 characters"
            }
        }
        @if a.source == Source::Dataset {
            p .muted .answer-src { "From the benchmark's dataset (a stored output that was judged)." }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn score(candidate: Option<Value>) -> Score {
        let mut v = json!({ "rubric": "r", "value": 0.5, "scored_by": "j" });
        if let Some(c) = candidate {
            v["detail"] = json!({ "candidate": c });
        }
        serde_json::from_value(v).unwrap()
    }

    fn event(output: &str) -> LlmEvent {
        serde_json::from_value(json!({ "model": "m", "output": output })).unwrap()
    }

    #[test]
    fn the_stored_candidate_wins_over_the_event_and_the_dataset() {
        let ev = event("from the event");
        let s = score(Some(
            json!({ "text": "from the candidate", "truncated": true }),
        ));
        let a = resolve(&s, Some(&ev), Some("from the dataset")).unwrap();
        assert_eq!(
            (a.text.as_str(), a.truncated, a.source),
            ("from the candidate", true, Source::Candidate)
        );
        let a = resolve(&score(None), Some(&ev), Some("from the dataset")).unwrap();
        assert_eq!(
            (a.text.as_str(), a.source),
            ("from the event", Source::Event)
        );
        let a = resolve(&score(None), None, Some("from the dataset")).unwrap();
        assert_eq!(a.source, Source::Dataset);
        assert!(resolve(&score(None), None, None).is_none());
    }

    #[test]
    fn a_truncated_answer_says_so_and_a_missing_one_says_not_stored() {
        let s = score(Some(json!({ "text": "cut", "truncated": true })));
        let html = full(resolve(&s, None, None).as_ref()).into_string();
        assert!(html.contains("truncated"), "{html}");
        assert!(full(None).into_string().contains(NOT_STORED));
    }

    #[test]
    fn a_candidate_from_several_drafts_says_it_is_the_first() {
        let mut s = score(Some(json!({ "text": "draft one" })));
        let d = s.detail.as_mut().unwrap();
        d.generation = serde_json::from_value(json!({ "candidates": 3 })).unwrap();
        let a = resolve(&s, None, None).unwrap();
        assert_eq!(a.first_of, Some(3));
        assert!(full(Some(&a)).into_string().contains("first of 3 drafts"));
    }
}
