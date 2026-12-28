//! What the model is asked. Every instruction here is this program's own words; whatever a trace or
//! a model wrote travels in a fenced block.

use lighttrack_core::{FailureMode, MAX_FAILURE_MODES};
use serde_json::{json, Value};

use super::ask::Question;
use super::group::ModeDraft;

/// Longest note carried into a grouping prompt, in characters.
const MAX_NOTE_CHARS: usize = 800;

/// Read one trace with no list in hand. It names no kind of failure, not even as an example: a
/// category suggested here is one every later note is bent towards.
pub(crate) fn note(trace_id: &str, text: &str) -> Question {
    Question {
        trace_id: trace_id.into(),
        instructions: "You are reading the full record of one run of an AI application, in the \
order it happened. Write down, in one to three plain sentences, what went wrong in this run: what \
the application did, what it should have done instead, and which step shows it. Describe this run in \
your own words. Do not sort it into a category and do not generalise. If nothing went wrong, say so; \
many runs are fine, and an invented fault is worse than none.\n\
Answer {\"went_wrong\": <true|false>, \"note\": \"<your sentences>\"}."
            .into(),
        blocks: vec![("RUN", text.to_string())],
        schema: json!({
            "type": "object",
            "properties": {
                "went_wrong": { "type": "boolean" },
                "note": { "type": "string" }
            },
            "required": ["went_wrong", "note"],
            "additionalProperties": false
        }),
    }
}

fn mode_properties() -> Value {
    json!({
        "key": { "type": "string", "description": "short lowercase kebab-case name" },
        "title": { "type": "string" },
        "definition": { "type": "string", "description": "what a run shows when it has this failure, in one to three sentences" },
        "exclusions": {
            "type": "array",
            "items": { "type": "string" },
            "description": "what looks like this failure and is not, one short line each"
        }
    })
}

/// Place one batch of notes: into the modes found so far, or into new ones.
pub(crate) fn group(modes: &[ModeDraft], notes: &[(u32, &str)]) -> Question {
    let listed: String = notes
        .iter()
        .map(|(n, t)| {
            let t: String = t.chars().take(MAX_NOTE_CHARS).collect();
            format!("[note {n}] {}\n", t.replace('\n', " "))
        })
        .collect();
    let mut item = json!({
        "type": "object",
        "properties": mode_properties(),
        "required": ["key", "title", "definition", "exclusions"],
        "additionalProperties": false
    });
    item["description"] = json!("a kind of failure no existing one covers");
    Question {
        trace_id: String::new(),
        instructions: "The NOTES block holds one reader's notes on runs of an AI application that \
went wrong, each with its number. The MODES block holds the kinds of failure named so far; it may be \
empty. Assign every note to the kind of failure it describes. Reuse an existing kind when its \
definition covers the note. Otherwise add a new kind, named after what the notes say and no broader \
than they support. A kind is defined by what the application did, not by the topic of the run. A \
note that describes two failures may be assigned twice. Refer to notes by number only.\n\
Answer {\"assignments\": [{\"note\": <number>, \"mode\": \"<key>\"}], \"new_modes\": [{\"key\", \
\"title\", \"definition\", \"exclusions\"}]}."
            .into(),
        blocks: vec![
            ("MODES", render_drafts(modes)),
            ("NOTES", listed),
        ],
        schema: json!({
            "type": "object",
            "properties": {
                "assignments": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "properties": {
                            "note": { "type": "integer" },
                            "mode": { "type": "string" }
                        },
                        "required": ["note", "mode"],
                        "additionalProperties": false
                    }
                },
                "new_modes": { "type": "array", "items": item }
            },
            "required": ["assignments", "new_modes"],
            "additionalProperties": false
        }),
    }
}

/// The last pass over the whole list: fold duplicates together and say what keeps the rest apart.
pub(crate) fn merge(modes: &[ModeDraft]) -> Question {
    let mut props = mode_properties();
    props["merges"] = json!({
        "type": "array",
        "items": { "type": "string" },
        "description": "the keys from MODES this entry replaces"
    });
    Question {
        trace_id: String::new(),
        instructions: format!(
            "The MODES block lists kinds of failure that were named batch by batch, so some may be \
the same failure under two names. Return the final list. Merge entries only when one reader could \
not tell them apart; keep the rest. For each, write a definition a second reader could apply to a \
new run, and exclusions that say what separates it from its neighbours in this list. Every key in \
MODES must appear in the \"merges\" of exactly one entry. Add no kind that is not there. At most \
{MAX_FAILURE_MODES} entries.\n\
Answer {{\"modes\": [{{\"key\", \"title\", \"definition\", \"exclusions\", \"merges\": [\"<key>\"]}}]}}."
        ),
        blocks: vec![("MODES", render_drafts(modes))],
        schema: json!({
            "type": "object",
            "properties": {
                "modes": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "properties": props,
                        "required": ["key", "title", "definition", "exclusions", "merges"],
                        "additionalProperties": false
                    }
                }
            },
            "required": ["modes"],
            "additionalProperties": false
        }),
    }
}

/// Tag one trace against a frozen list.
pub(crate) fn tag(modes: &[FailureMode], trace_id: &str, text: &str) -> Question {
    let keys: Vec<&str> = modes.iter().map(|m| m.key.as_str()).collect();
    Question {
        trace_id: trace_id.into(),
        instructions: "The RUN block is the full record of one run of an AI application. The MODES \
block defines the failures to look for. Decide which of them this run shows. Apply each definition as \
written; when something matches one of a mode's \"not this\" lines, it is not that mode.\n\
Set \"outcome\" to:\n\
- \"no_failure\" when nothing went wrong (\"modes\" is empty);\n\
- \"modes\" when the run shows one or more of the listed failures (list only those it shows);\n\
- \"none_fit\" when the run failed in a way no listed mode describes (\"modes\" is empty). Do not \
stretch a definition to avoid this answer.\n\
For each mode give a score above 0 and up to 1 for how clearly the run shows it, and in \
\"evidence_step\" the number of the [step N] that shows it best, or 0 when the text has no such \
marker.\n\
Answer {\"outcome\": \"no_failure|modes|none_fit\", \"modes\": [{\"key\": \"<key>\", \"score\": \
<number>, \"evidence_step\": <number>}]}."
            .into(),
        blocks: vec![
            ("MODES", render(modes)),
            ("RUN", text.to_string()),
        ],
        schema: json!({
            "type": "object",
            "properties": {
                "outcome": { "type": "string", "enum": ["no_failure", "modes", "none_fit"] },
                "modes": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "properties": {
                            "key": { "type": "string", "enum": keys },
                            "score": { "type": "number" },
                            "evidence_step": { "type": "integer" }
                        },
                        "required": ["key", "score", "evidence_step"],
                        "additionalProperties": false
                    }
                }
            },
            "required": ["outcome", "modes"],
            "additionalProperties": false
        }),
    }
}

fn render_drafts(drafts: &[ModeDraft]) -> String {
    let modes: Vec<FailureMode> = drafts.iter().map(|d| d.mode.clone()).collect();
    render(&modes)
}

fn render(modes: &[FailureMode]) -> String {
    if modes.is_empty() {
        return "(none yet)".into();
    }
    modes
        .iter()
        .map(|m| {
            let not: String = m
                .exclusions
                .iter()
                .map(|x| format!("  not this: {x}\n"))
                .collect();
            format!("{}: {}\n  {}\n{not}", m.key, m.title, m.definition)
        })
        .collect()
}
