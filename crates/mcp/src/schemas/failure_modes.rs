//! Output shapes for the failure-mode tools (M34). The descriptions repeat what a count is not:
//! this is the text a model has in front of it when it decides what to tell somebody.

use serde_json::{json, Value};

fn mode() -> Value {
    super::obj(json!({
        "key": {"type":"string"}, "title": {"type":"string"}, "definition": {"type":"string"},
        "exclusions": {"type":"array","items":{"type":"string"},"description":"what looks like this mode and does not count"},
        "example_trace_ids": {"type":"array","items":{"type":"string"}}
    }))
}

/// One list, in full.
pub(super) fn taxonomy() -> Value {
    json!({
        "type": "object",
        "additionalProperties": true,
        "required": ["id", "name", "version", "status", "modes"],
        "properties": {
            "id": {"type":"string"}, "project_id": {"type":"string"}, "name": {"type":"string"},
            "version": {"type":"integer"},
            "status": {"type":"string","enum":["draft","frozen"]},
            "modes": {"type":"array","items": mode()},
            "traces_read": {"type":"integer"},
            "last_new_mode_at": {"type":"integer","description":"position of the trace that last added a mode; far below traces_read means the reading had stopped finding new ones"},
            "proposed_by": {"type":"string"}, "created_at": {"type":"string"},
            "frozen_at": {"type":"string"},
            "frozen_by": {"type":"string","description":"the key that froze it. Agents may freeze, so this does not by itself mean a person read the names"}
        }
    })
}

pub(super) fn taxonomies() -> Value {
    json!({
        "type": "object",
        "additionalProperties": true,
        "required": ["taxonomies"],
        "properties": { "taxonomies": {"type":"array","items": taxonomy()} }
    })
}

pub(super) fn annotations() -> Value {
    json!({
        "type": "object",
        "additionalProperties": true,
        "required": ["annotations"],
        "properties": {
            "next_cursor": {"type":"string"},
            "annotations": {"type":"array","items": super::obj(json!({
                "id": {"type":"string"}, "project_id": {"type":"string"},
                "trace_id": {"type":"string"}, "taxonomy_id": {"type":"string"},
                "modes": {"type":"array","description":"empty with none_fit false: no failure was seen","items": super::obj(json!({
                    "key": {"type":"string"},
                    "score": {"type":"number","description":"0..1 strength; an ordering, not a probability"},
                    "evidence_span_id": {"type":"string"}
                }))},
                "none_fit": {"type":"boolean","description":"it failed in a way no mode names"},
                "annotator": {"type":"string"}, "evidence_digest": {"type":"string"},
                "cost_usd": {"type":"number"}, "created_at": {"type":"string"}
            }))}
        }
    })
}

/// The per-mode counts. Only `state` and `note` are always there: with no frozen list there is
/// nothing to count, and a zero would read as "nothing fails".
pub(super) fn summary() -> Value {
    let count = json!({"type":"integer"});
    json!({
        "type": "object",
        "additionalProperties": true,
        "required": ["project_id", "state", "note"],
        "properties": {
            "project_id": {"type":"string"},
            "state": {"type":"string","enum":["no_taxonomy","draft_only","nothing_tagged","tagged"]},
            "note": {"type":"string","description":"what these counts do and do not say; repeat it with them"},
            "taxonomy": {"type":"object","description":"the list counted under: id, name, version, status, frozen_by"},
            "bucket": {"type":"string","enum":["day","week"]},
            "traces_tagged": count, "clean": count,
            "none_fit": {"type":"integer","description":"traces failing in a way no mode names; a rising count means the list needs a new version"},
            "random_traces": {"type":"integer","description":"tagged traces picked at random, the only ones a share is estimated from"},
            "random_admitted": {"type":"integer","description":"traces picked at random, tagged or not"},
            "modes": {"type":"array","items": super::obj(json!({
                "key": {"type":"string"}, "title": {"type":"string"},
                "tagged": {"type":"integer","description":"tagged traces showing this mode. NOT a rate: most were picked for looking suspicious"},
                "first_seen": {"type":"string","description":"when the first such trace happened"},
                "last_seen": {"type":"string"},
                "example_trace_ids": {"type":"array","items":{"type":"string"}},
                "buckets": {"type":"array","items": super::obj(json!({
                    "start": {"type":"string","description":"YYYY-MM-DD, UTC"}, "count": count
                }))},
                "estimated_share": {"type":"number","description":"0..1 share of traffic, from randomly picked traces only; absent below 30 of them"}
            }))}
        }
    })
}
