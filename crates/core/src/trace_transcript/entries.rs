//! One stored `input` or `output` value as a list of entries: messages, tool calls, tool results.
//!
//! Payloads arrive in whatever shape the calling SDK used. The OpenAI, Anthropic, Gemini and
//! OpenTelemetry shapes are read into the same entries, so a message is recognised as the one
//! already shown even when the output was logged in one shape and the history in another. Whatever
//! is not recognised is kept as JSON: a reader who cannot parse a part must still see it.

use serde_json::{Map, Value};

use super::shapes::{
    arguments, elided, encoded, first_str, is_answer, is_empty, is_item, result_text, speaker,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Kind {
    Text,
    Call,
    Result,
    /// JSON kept as it was stored.
    Raw,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Entry {
    pub(super) kind: Kind,
    pub(super) role: String,
    pub(super) text: String,
    /// The tool a call names, or a result names itself.
    pub(super) tool: Option<String>,
    pub(super) call_id: Option<String>,
}

/// Bookkeeping that changes on every call and says nothing about the run. Everything else
/// unrecognised is printed.
pub(super) const NOISE: &[&str] = &[
    "id",
    "object",
    "type",
    "index",
    "created",
    "created_at",
    "usage",
    "usageMetadata",
    "responseId",
    "logprobs",
    "system_fingerprint",
    "service_tier",
    "cache_control",
    "signature",
    "thoughtSignature",
];

/// Left out of a request or response, where they name the model that answered: a judge is told to
/// ignore it. Inside a message the same key is the application's own.
const MODEL_KEYS: &[&str] = &["model", "modelVersion"];

/// How a call that simply finished says so.
const ORDINARY_STOPS: &[&str] = &[
    "stop",
    "STOP",
    "end_turn",
    "tool_calls",
    "tool_use",
    "completed",
];

pub(super) fn of_input(v: &Value) -> Vec<Entry> {
    Reader::new("user", "input").read(v)
}

pub(super) fn of_output(v: &Value) -> Vec<Entry> {
    Reader::new("assistant", "output").read(v)
}

struct Reader {
    /// The role of text that does not name one.
    role: &'static str,
    /// The label of a value no shape matched.
    side: &'static str,
    out: Vec<Entry>,
}

impl Reader {
    fn new(role: &'static str, side: &'static str) -> Self {
        Reader {
            role,
            side,
            out: Vec::new(),
        }
    }

    fn read(mut self, v: &Value) -> Vec<Entry> {
        self.value(v, self.role);
        self.out
    }

    fn push(&mut self, kind: Kind, role: &str, text: String) {
        if !text.trim().is_empty() {
            self.out.push(Entry {
                kind,
                role: role.to_string(),
                text,
                tool: None,
                call_id: None,
            });
        }
    }

    fn raw(&mut self, role: &str, v: &Value) {
        if !is_empty(v) {
            self.push(Kind::Raw, role, elided(v).to_string());
        }
    }

    fn value(&mut self, v: &Value, role: &str) {
        match v {
            Value::String(s) => match encoded(s) {
                Some(inner) => self.value(&inner, role),
                None => self.push(Kind::Text, role, s.clone()),
            },
            Value::Array(items) if items.iter().any(is_item) => {
                items.iter().for_each(|i| self.item(i, role));
            }
            Value::Object(o) => self.object(o, v, role),
            _ => self.raw(self.side, v),
        }
    }

    /// A whole request or response, or a single message.
    fn object(&mut self, o: &Map<String, Value>, v: &Value, role: &str) {
        let list = |k: &str| o.get(k).and_then(Value::as_array);
        if let Some(messages) = list("messages") {
            self.system(o.get("system"));
            messages.iter().for_each(|m| self.item(m, role));
            self.rest(o, &["messages", "system"], self.side);
        } else if let Some(contents) = list("contents") {
            self.system(o.get("systemInstruction"));
            self.system(o.get("system_instruction"));
            contents.iter().for_each(|m| self.item(m, role));
            self.rest(
                o,
                &["contents", "systemInstruction", "system_instruction"],
                self.side,
            );
        } else if let Some((key, answers)) = ["choices", "candidates"]
            .iter()
            .find_map(|k| list(k).map(|a| (*k, a)))
            .filter(|(_, a)| a.iter().any(is_answer))
        {
            for a in answers {
                match a.as_object() {
                    Some(c) if is_answer(a) => {
                        for k in ["message", "content"] {
                            if let Some(m) = c.get(k) {
                                self.value(m, "assistant");
                            }
                        }
                        self.rest(c, &["message", "content"], self.side);
                    }
                    _ => self.raw(self.side, a),
                }
            }
            self.rest(o, &[key], self.side);
        } else if let Some(items) = list("output").filter(|a| a.iter().any(is_item)) {
            items.iter().for_each(|m| self.item(m, "assistant"));
            self.rest(o, &["output"], self.side);
        } else if let Some(input) = o.get("input").filter(|i| {
            o.contains_key("instructions")
                || i.as_array().is_some_and(|a| a.iter().any(is_item)) && !is_item(v)
        }) {
            self.system(o.get("instructions"));
            self.value(input, role);
            self.rest(o, &["input", "instructions"], self.side);
        } else if let Some(m) = o.get("message").filter(|m| is_item(m)) {
            self.item(m, "assistant");
            self.rest(o, &["message"], self.side);
        } else if is_item(v) || o.get("parts").is_some_and(Value::is_array) {
            self.item(v, role);
        } else if o
            .get("content")
            .and_then(Value::as_array)
            .is_some_and(|a| a.iter().any(is_item))
        {
            self.message(o, role);
        } else {
            self.raw(self.side, v);
        }
    }

    fn system(&mut self, v: Option<&Value>) {
        if let Some(v) = v.filter(|v| !is_empty(v)) {
            self.value(v, "system");
        }
    }

    /// One element of a conversation: a message, or a content block.
    fn item(&mut self, v: &Value, role: &str) {
        let Some(o) = v.as_object() else {
            return match v {
                Value::String(s) => self.push(Kind::Text, role, s.clone()),
                _ => self.raw(role, v),
            };
        };
        let kind = o.get("type").and_then(Value::as_str).unwrap_or("");
        if o.contains_key("role")
            || kind == "message"
            || o.get("parts").is_some_and(Value::is_array)
        {
            return self.message(o, role);
        }
        if let Some(c) = o.get("functionCall").and_then(Value::as_object) {
            self.call(c, role);
            return self.rest(o, &["functionCall"], role);
        }
        if let Some(r) = o.get("functionResponse").and_then(Value::as_object) {
            self.result(r);
            return self.rest(o, &["functionResponse"], role);
        }
        match kind {
            "human" | "ai" | "system" | "tool" if o.contains_key("content") => {
                self.message(o, kind)
            }
            "tool_use" | "tool_call" | "tool-call" | "function_call" | "function" => {
                self.call(o, role)
            }
            "tool_result" | "tool-result" | "function_call_output" | "tool_call_response" => {
                self.result(o)
            }
            "" | "text" | "input_text" | "output_text" | "thinking" => {
                let speaker = if kind == "thinking" || o.get("thought") == Some(&Value::Bool(true))
                {
                    format!("{role} thinking")
                } else {
                    role.to_string()
                };
                match ["text", "thinking", "content"]
                    .iter()
                    .find_map(|k| o.get(*k).and_then(Value::as_str).map(|s| (*k, s)))
                {
                    Some((k, s)) => {
                        self.push(Kind::Text, &speaker, s.to_string());
                        self.rest(o, &[k, "thought"], role);
                    }
                    None => self.raw(role, v),
                }
            }
            _ => self.raw(role, v),
        }
    }

    fn message(&mut self, o: &Map<String, Value>, default: &str) {
        let role = speaker(o.get("role").and_then(Value::as_str).unwrap_or(default));
        if role == "tool" {
            return self.result(o);
        }
        for k in ["content", "parts"] {
            match o.get(k) {
                Some(Value::Array(items)) => items.iter().for_each(|i| self.item(i, &role)),
                Some(Value::String(s)) => self.push(Kind::Text, &role, s.clone()),
                Some(c @ Value::Object(_)) => self.value(c, &role),
                Some(c) => self.raw(&role, c),
                None => {}
            }
        }
        for c in o
            .get("tool_calls")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            match c.as_object() {
                Some(c) => self.call(c, &role),
                None => self.raw(&role, c),
            }
        }
        if let Some(c) = o.get("function_call").and_then(Value::as_object) {
            self.call(c, &role);
        }
        let mut read = vec!["role", "content", "parts", "function_call"];
        if o.get("tool_calls").is_some_and(Value::is_array) {
            read.push("tool_calls");
        }
        self.rest(o, &read, &role);
    }

    /// A tool call. OpenAI nests name and arguments under `function`; everyone else does not.
    fn call(&mut self, o: &Map<String, Value>, role: &str) {
        if let Some(f) = o.get("function").and_then(Value::as_object) {
            let mut flat = f.clone();
            if let Some(id) = o.get("id") {
                flat.insert("id".into(), id.clone());
            }
            self.call(&flat, role);
            return self.rest(o, &["function"], role);
        }
        let (name_key, name) = first_str(o, &["name", "toolName"]).unwrap_or(("name", "?"));
        let args = ["arguments", "input", "args"]
            .iter()
            .find(|k| o.contains_key(**k));
        let text = args
            .and_then(|k| o.get(*k))
            .map(arguments)
            .unwrap_or_default();
        self.out.push(Entry {
            kind: Kind::Call,
            role: role.to_string(),
            text: format!("{name}({text})"),
            tool: Some(name.to_string()),
            // `call_id` first: a Responses API call carries both, and results cite that one.
            call_id: first_str(o, &["call_id", "id", "toolCallId"]).map(|(_, s)| s.to_string()),
        });
        let mut read = vec![name_key, "call_id", "toolCallId", "status"];
        read.extend(args);
        self.rest(o, &read, role);
    }

    /// What a tool answered. The role is always `tool`: Anthropic sends results in a user turn.
    fn result(&mut self, o: &Map<String, Value>) {
        const BODIES: &[&str] = &["content", "output", "result", "response", "parts"];
        const IDS: &[&str] = &["tool_call_id", "tool_use_id", "call_id", "toolCallId", "id"];
        let named = first_str(o, &["name", "toolName"]);
        let text = BODIES
            .iter()
            .filter_map(|k| o.get(*k))
            .map(result_text)
            .filter(|t| !t.is_empty())
            .collect::<Vec<_>>()
            .join("\n");
        self.out.push(Entry {
            kind: Kind::Result,
            role: "tool".into(),
            // An empty result is still a result: the call it answers would read as unanswered.
            text: if text.is_empty() {
                "(empty)".into()
            } else {
                text
            },
            tool: named.map(|(_, s)| s.to_string()),
            call_id: first_str(o, IDS).map(|(_, s)| s.to_string()),
        });
        let mut read = vec!["role", "name", "toolName", "status"];
        read.extend(BODIES);
        read.extend(IDS);
        self.rest(o, &read, "tool");
    }

    /// Print every key the shape's reader did not use, so a field nobody planned for is not lost.
    fn rest(&mut self, o: &Map<String, Value>, read: &[&str], role: &str) {
        for (k, v) in o {
            if read.contains(&k.as_str()) || NOISE.contains(&k.as_str()) {
                continue;
            }
            if role == self.side && MODEL_KEYS.contains(&k.as_str()) {
                continue;
            }
            // An unset flag and an ordinary stop are the same on every message.
            let ordinary = v.as_str().is_some_and(|s| ORDINARY_STOPS.contains(&s));
            if is_empty(v) || *v == Value::Bool(false) || ordinary {
                continue;
            }
            self.push(Kind::Raw, role, format!("{k}: {}", elided(v)));
        }
    }
}
