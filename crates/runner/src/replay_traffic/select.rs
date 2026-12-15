//! Which recorded requests a replay can use, and which it draws.
//!
//! Eligibility is decided per event and **refused by name**: every event the window held is either
//! replayable or counted under the one reason that ruled it out, so `eligible / of` is never a bare
//! ratio. The order of the checks is the order of the reasons below — a row whose payload was
//! hashed at the boundary is "redaction", not "no input", because that is what an operator can
//! change.

use std::collections::BTreeMap;

use anyhow::anyhow;
use lighttrack_core::time::Timestamp;
use serde_json::Value;

use lighttrack_core::{LlmEvent, Redaction, Status};

/// Why an event cannot be replayed. `as_str` is the key it is counted under in
/// `window.ineligible`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Refusal {
    StatusNotSuccess,
    RedactionHash,
    RedactionDrop,
    NoRedactionStamp,
    NoInput,
    NoOutput,
    Tools,
    MultiTurn,
    UnsupportedInput,
    UnsupportedOutput,
}

impl Refusal {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Refusal::StatusNotSuccess => "status_not_success",
            Refusal::RedactionHash => "redaction_hash",
            Refusal::RedactionDrop => "redaction_drop",
            Refusal::NoRedactionStamp => "no_redaction_stamp",
            Refusal::NoInput => "no_input",
            Refusal::NoOutput => "no_output",
            Refusal::Tools => "tools",
            Refusal::MultiTurn => "multi_turn",
            Refusal::UnsupportedInput => "unsupported_input",
            Refusal::UnsupportedOutput => "unsupported_output",
        }
    }

    /// The reason as an operator would say it, for the zero-eligible error.
    fn spoken(key: &str) -> &str {
        match key {
            "status_not_success" => "the request did not succeed",
            "redaction_hash" => "project redaction is hash",
            "redaction_drop" => "project redaction is drop",
            "no_redaction_stamp" => "the row predates redaction stamping",
            "no_input" => "no input was recorded",
            "no_output" => "no output was recorded",
            "tools" => "the request used tools",
            "multi_turn" => "the request has more than one turn",
            "unsupported_input" => "the stored input is not a prompt this build can replay",
            "unsupported_output" => "the stored output is not plain text",
            other => other,
        }
    }
}

/// One recorded request a candidate can be asked again.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Replayable {
    pub(crate) event_id: String,
    /// The trace the request belongs to: an outcome may have been reported against it.
    pub(crate) trace_id: Option<String>,
    pub(crate) ts: Timestamp,
    /// The request's own system prompt, when it had one.
    pub(crate) system: Option<String>,
    pub(crate) user: String,
    pub(crate) served_output: String,
    /// `provider/model` that answered in production.
    pub(crate) served_target: String,
    /// The ingest scrub rewrote spans of the stored text: the candidate sees the scrubbed input.
    pub(crate) scrubbed: bool,
}

/// A message's text: a plain string, or text parts joined. `None` for anything else (an image
/// part, a tool result) — which makes the whole request unsupported rather than half-replayed.
fn content_text(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Array(parts) => parts
            .iter()
            .map(|p| match p.get("type").and_then(Value::as_str) {
                Some("text") | None => p.get("text").and_then(Value::as_str),
                _ => None,
            })
            .collect::<Option<Vec<_>>>()
            .map(|t| t.join("")),
        _ => None,
    }
}

/// `(system, user)` out of a stored input: a bare string, the gateway's `{ system, messages }`, or
/// a bare message array.
fn prompt_of(input: &Value) -> Result<(Option<String>, String), Refusal> {
    let (mut system, messages) = match input {
        Value::String(s) if s.trim().is_empty() => return Err(Refusal::NoInput),
        Value::String(s) => return Ok((None, s.clone())),
        Value::Array(m) => (None, m),
        Value::Object(o) => {
            let system = o.get("system").and_then(Value::as_str).map(str::to_string);
            match o.get("messages").and_then(Value::as_array) {
                Some(m) => (system, m),
                None => return Err(Refusal::UnsupportedInput),
            }
        }
        _ => return Err(Refusal::UnsupportedInput),
    };
    let mut user = None;
    for m in messages {
        let role = m.get("role").and_then(Value::as_str).unwrap_or("");
        let text = m.get("content").and_then(content_text);
        match role {
            "system" | "developer" if system.is_none() => {
                system = Some(text.ok_or(Refusal::UnsupportedInput)?);
            }
            "user" if user.is_none() => user = Some(text.ok_or(Refusal::UnsupportedInput)?),
            "tool" | "function" => return Err(Refusal::Tools),
            // A second user turn, an assistant turn, a second system turn: a conversation.
            _ => return Err(Refusal::MultiTurn),
        }
    }
    let system = system.filter(|s| !s.is_empty());
    match user.filter(|u| !u.trim().is_empty()) {
        Some(u) => Ok((system, u)),
        None => Err(Refusal::NoInput),
    }
}

/// The single user turn of a stored input, when it has exactly that shape. What a mined case is
/// built from, so a case and a replay of the same event ask the same question.
pub(crate) fn user_text(input: &Value) -> Option<String> {
    prompt_of(input).ok().map(|(_, user)| user)
}

pub(crate) fn classify(ev: &LlmEvent) -> Result<Replayable, Refusal> {
    if ev.status != Status::Success {
        return Err(Refusal::StatusNotSuccess);
    }
    let stamp = ev.redaction().ok_or(Refusal::NoRedactionStamp)?;
    match stamp.policy {
        Redaction::None => {}
        Redaction::Hash => return Err(Refusal::RedactionHash),
        Redaction::Drop => return Err(Refusal::RedactionDrop),
    }
    let input = ev.input.as_ref().filter(|v| !v.is_null());
    let output = ev.output.as_ref().filter(|v| !v.is_null());
    let (input, output) = (
        input.ok_or(Refusal::NoInput)?,
        output.ok_or(Refusal::NoOutput)?,
    );
    let used_tools = ev.metadata["gateway"]["tools"].as_bool() == Some(true)
        || output.get("tool_calls").is_some_and(|c| !c.is_null());
    if used_tools {
        return Err(Refusal::Tools);
    }
    let (system, user) = prompt_of(input)?;
    let served_output = match output {
        Value::String(s) => s.clone(),
        Value::Object(o) => o
            .get("content")
            .and_then(content_text)
            .ok_or(Refusal::UnsupportedOutput)?,
        _ => return Err(Refusal::UnsupportedOutput),
    };
    if served_output.is_empty() {
        return Err(Refusal::NoOutput);
    }
    Ok(Replayable {
        event_id: ev.id.clone(),
        trace_id: ev.trace_id.clone(),
        ts: ev.ts,
        system,
        user,
        served_output,
        served_target: format!("{}/{}", ev.provider, ev.model),
        scrubbed: stamp.spans > 0,
    })
}

/// A window's events, sorted into what can be replayed and why the rest cannot.
#[derive(Debug, Default)]
pub(crate) struct Selection {
    pub(crate) of: u32,
    pub(crate) eligible: Vec<Replayable>,
    pub(crate) ineligible: BTreeMap<String, u32>,
}

pub(crate) fn select(events: &[LlmEvent]) -> Selection {
    let mut out = Selection {
        of: events.len() as u32,
        ..Selection::default()
    };
    for ev in events {
        match classify(ev) {
            Ok(r) => out.eligible.push(r),
            Err(why) => *out.ineligible.entry(why.as_str().to_string()).or_default() += 1,
        }
    }
    out
}

impl Selection {
    /// The error a replay with nothing to replay exits on: the commonest refusal first, in words.
    pub(crate) fn nothing_eligible(&self) -> anyhow::Error {
        if self.of == 0 {
            return anyhow!("no events in the window: nothing was recorded to replay");
        }
        let mut reasons: Vec<(&String, &u32)> = self.ineligible.iter().collect();
        reasons.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
        let said = reasons
            .iter()
            .map(|(k, n)| format!("{} ({n})", Refusal::spoken(k)))
            .collect::<Vec<_>>()
            .join("; ");
        anyhow!(
            "no replayable events: 0 eligible of {} in the window — {said}",
            self.of
        )
    }
}
