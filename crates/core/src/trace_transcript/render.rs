//! The walk that turns a trace into printed parts: what each step adds, in the order it happened.

use std::collections::HashMap;

use serde_json::Value;

use super::entries::{self, Entry, Kind};
use super::events_in_order;
use super::shapes;
use super::shorten::{self, Part};
use crate::trace::{Trace, TraceSpan};
use crate::{LlmEvent, Operation, Status};

/// Shortest prompt whose repetition at the start of a later one is taken for history. A shared
/// opening of a few words is two prompts, not one continued.
const MIN_REPEAT: usize = 200;

/// The position of the last span below `s`, recorded for every span on the way.
fn finishes_after(s: &TraceSpan, position: &HashMap<&str, usize>, last: &mut [usize]) -> usize {
    let own = position.get(s.event.id.as_str()).copied().unwrap_or(0);
    let below = s
        .children
        .iter()
        .map(|c| finishes_after(c, position, last))
        .fold(own, usize::max);
    if let Some(slot) = last.get_mut(own) {
        *slot = below;
    }
    below
}

/// How one step ended, in the order steps finished.
pub(super) struct Finish {
    pub(super) leaf: bool,
    /// It stored an output, of any kind.
    pub(super) answered: bool,
    /// That output holds something other than tool calls.
    pub(super) has_answer_text: bool,
    pub(super) cut_off: bool,
}

#[derive(Default)]
pub(super) struct Rendering {
    pub(super) parts: Vec<Part>,
    pub(super) steps: usize,
    pub(super) has_text: bool,
    pub(super) tool_requests: Vec<String>,
    pub(super) finish_order: Vec<Finish>,
    /// How many times each entry has been printed. Counted, not merely noted: a user who says
    /// "yes" twice said it twice.
    shown: HashMap<Key, usize>,
    /// The part that last printed an entry, to find the final answer when a wrapper repeats it.
    printed_at: HashMap<Key, usize>,
    tool_names: HashMap<String, String>,
    plain_inputs: Vec<String>,
    first_request: Option<usize>,
    final_answer: Option<usize>,
}

impl Rendering {
    pub(super) fn of(trace: &Trace) -> Rendering {
        let events = events_in_order(trace);
        let position: HashMap<&str, usize> = events
            .iter()
            .enumerate()
            .map(|(i, e)| (e.id.as_str(), i))
            .collect();
        // A span with children finishes after them, so its output is printed there: an agent's own
        // span starts first and holds the answer given last.
        let mut last_below: Vec<usize> = (0..events.len()).collect();
        for s in &trace.spans {
            finishes_after(s, &position, &mut last_below);
        }
        let mut closing: Vec<Vec<usize>> = vec![Vec::new(); events.len()];
        for (i, &last) in last_below.iter().enumerate().filter(|(i, l)| i != *l) {
            closing[last].push(i);
        }

        let mut r = Rendering {
            steps: events.len(),
            ..Default::default()
        };
        for (i, e) in events.iter().enumerate() {
            let mut heading = format!("[step {}]", i + 1);
            if let Some(name) = e.name.as_deref().filter(|n| !n.trim().is_empty()) {
                heading.push(' ');
                heading.push_str(name);
            }
            r.heading(i + 1, heading);
            r.input(i + 1, e);
            if last_below[i] == i {
                r.finish(i + 1, e, true);
            }
            // Innermost first: the span that started last closes first.
            for &w in closing[i].iter().rev() {
                let e = events[w];
                if stored(&e.output).is_some() || e.status != Status::Success {
                    r.heading(w + 1, format!("[step {} finished]", w + 1));
                }
                r.finish(w + 1, e, false);
            }
        }
        let first = r
            .first_request
            .or_else(|| r.parts.iter().position(|p| !p.body.is_empty()));
        for i in [first, r.final_answer].into_iter().flatten() {
            r.parts[i].pinned = true;
        }
        r
    }

    pub(super) fn digest(&self) -> String {
        crate::trace::fingerprint(&[shorten::whole(&self.parts).as_str()])
    }

    /// Open a step. Its heading is a part of its own, so it is never cut into.
    fn heading(&mut self, step: usize, head: String) {
        self.parts.push(Part {
            step,
            head,
            ..Default::default()
        });
    }

    fn input(&mut self, step: usize, e: &LlmEvent) {
        let Some(v) = stored(&e.input) else { return };
        if let Value::String(s) = v {
            if let Some(rest) = self.continues(s) {
                self.has_text = true;
                return self.print(step, &rest);
            }
        }
        let mut in_step: HashMap<Key, usize> = HashMap::new();
        for entry in entries::of_input(v) {
            self.has_text = true;
            let n = in_step.entry(key(&entry)).or_default();
            *n += 1;
            if *n > self.shown.get(&key(&entry)).copied().unwrap_or(0) {
                self.print(step, &entry);
            }
        }
    }

    /// A prompt kept as one string repeats history as a prefix. What follows the longest prompt
    /// already shown, when `s` starts with one.
    fn continues(&mut self, s: &str) -> Option<Entry> {
        let known = self
            .plain_inputs
            .iter()
            .filter(|p| p.len() >= MIN_REPEAT && s.len() > p.len() && s.starts_with(p.as_str()))
            .map(String::len)
            .max();
        self.plain_inputs.push(s.to_string());
        known.map(|n| Entry {
            kind: Kind::Text,
            role: "user (continuing the input above)".into(),
            text: s[n..].to_string(),
            tool: None,
            call_id: None,
        })
    }

    /// Print what a step produced. A leaf's output is a new event even when its words are not; a
    /// wrapper's usually repeats its last child's.
    fn finish(&mut self, step: usize, e: &LlmEvent, leaf: bool) {
        let mut f = Finish {
            leaf,
            answered: false,
            has_answer_text: false,
            cut_off: shapes::cut_off(e),
        };
        for entry in stored(&e.output)
            .map(entries::of_output)
            .unwrap_or_default()
        {
            self.has_text = true;
            f.answered = true;
            let k = key(&entry);
            if leaf || !self.shown.contains_key(&k) {
                self.print(step, &entry);
            } else {
                let head = format!("{}: ", entry.role);
                self.parts.push(Part {
                    step,
                    head,
                    body: "(as already shown above)".into(),
                    pinned: false,
                });
            }
            if matches!(entry.kind, Kind::Text | Kind::Raw) {
                f.has_answer_text = true;
                self.final_answer = self.printed_at.get(&k).copied().or(self.final_answer);
            }
        }
        // An embedding stores no answer and is not expected to.
        if e.operation != Operation::Embedding {
            self.finish_order.push(f);
        }
        if e.status != Status::Success {
            self.parts.push(Part {
                step,
                head: format!("{}: ", e.status.as_str()),
                body: e.error.clone().unwrap_or_else(|| "(no message)".into()),
                pinned: false,
            });
        }
    }

    fn print(&mut self, step: usize, entry: &Entry) {
        let k = key(entry);
        *self.shown.entry(k.clone()).or_default() += 1;
        self.printed_at.insert(k, self.parts.len());
        let named = entry.tool.clone().or_else(|| {
            let id = entry.call_id.as_ref()?;
            self.tool_names.get(id).cloned()
        });
        let head = match entry.kind {
            Kind::Text => format!("{}: ", entry.role),
            Kind::Raw => format!("{}, as stored: ", entry.role),
            Kind::Result => match named {
                Some(n) => format!("tool result ({n}): "),
                None => "tool result: ".to_string(),
            },
            Kind::Call => {
                if let (Some(id), Some(tool)) = (&entry.call_id, &entry.tool) {
                    self.tool_names.insert(id.clone(), tool.clone());
                }
                self.tool_requests.push(entry.text.clone());
                format!("{} calls ", entry.role)
            }
        };
        if entry.kind == Kind::Text && entry.role == "user" {
            self.first_request.get_or_insert(self.parts.len());
        }
        self.parts.push(Part {
            step,
            head,
            body: entry.text.clone(),
            pinned: false,
        });
    }
}

fn stored(v: &Option<Value>) -> Option<&Value> {
    v.as_ref().filter(|v| !v.is_null())
}

type Key = (Kind, String, String);

/// What makes two entries the same one. The call id is left out: a history rebuilt by the caller
/// need not keep it.
fn key(e: &Entry) -> Key {
    (e.kind, e.role.clone(), e.text.trim().to_string())
}
