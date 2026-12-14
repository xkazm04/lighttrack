//! The emitter on the schema shapes plans carry.

use super::*;
use serde_json::json;

#[test]
fn an_input_object_is_strict_and_unbounded_integers_lose_zods_range() {
    let s = json!({
        "type": "object", "additionalProperties": false, "required": ["id"],
        "properties": {
            "id": {"type": "string", "description": "The id."},
            "limit": {"type": "integer", "maximum": 200, "default": 50},
            "status": {"type": "string", "enum": ["a", "b"]},
            "pet-tag": {"type": ["string", "null"]}
        }
    });
    let got = emit(&s, Mode::Input, 0);
    assert!(got.starts_with("z.strictObject({\n"), "{got}");
    assert!(
        got.contains("  id: z.string().meta({ description: \"The id.\" }),"),
        "{got}"
    );
    assert!(
        got.contains("limit: z.int().max(200).default(50).meta({ minimum: undefined }),"),
        "{got}"
    );
    assert!(
        got.contains("status: z.enum([\"a\", \"b\"]).optional(),"),
        "{got}"
    );
    assert!(
        got.contains("\"pet-tag\": z.string().nullable().optional(),"),
        "{got}"
    );
    assert!(emit(&s, Mode::Output, 0).starts_with("z.object({"));
}

#[test]
fn arrays_unions_bounds_and_unknowns() {
    let arr = json!({"type": "array", "items": {"type": "integer", "minimum": 1}, "maxItems": 3});
    assert_eq!(
        emit(&arr, Mode::Output, 0),
        "z.array(z.int().min(1).meta({ maximum: undefined })).max(3)"
    );
    let any = json!({"anyOf": [{"type": "string"}, {"type": "boolean"}], "description": "x"});
    assert_eq!(
        emit(&any, Mode::Input, 0),
        "z.union([z.string(), z.boolean()]).meta({ description: \"x\" })"
    );
    assert_eq!(
        emit(
            &json!({"exclusiveMinimum": 0, "type": "number"}),
            Mode::Input,
            0
        ),
        "z.number().gt(0)"
    );
    assert_eq!(emit(&json!({"$ref": "#/x"}), Mode::Input, 0), "z.unknown()");
    assert_eq!(
        emit(&json!({"type": "object"}), Mode::Output, 0),
        "z.looseObject({})"
    );
    assert_eq!(
        emit(
            &json!({"type": "string", "pattern": "^a+$"}),
            Mode::Input,
            0
        ),
        "z.string().regex(new RegExp(\"^a+$\"))"
    );
}
