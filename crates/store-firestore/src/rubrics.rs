//! `rubrics` collection.

use serde_json::{json, Value};

use lighttrack_core::Rubric;
use lighttrack_store::Result;

use crate::codec::*;
use crate::rest::Rest;

pub(crate) fn create_rubric(rest: &Rest, r: &Rubric) -> Result<()> {
    rest.put_doc("rubrics", &r.id, &fields(r)?)
}

fn fields(r: &Rubric) -> Result<Fields> {
    let mut m = Fields::new();
    m.insert("id".into(), json!(r.id));
    m.insert("project_id".into(), json!(r.project_id));
    m.insert("name".into(), json!(r.name));
    m.insert(
        "dimensions".into(),
        json!(serde_json::to_string(&r.dimensions)?),
    );
    m.insert("threshold".into(), json!(r.threshold));
    m.insert("created_at".into(), json!(fmt_ts(r.created_at)));
    // A rubric edit changes what a score means, so which generation this is and what it
    // replaces ride on the row (M9-C). A new version is a new document, never a mutation.
    m.insert("version".into(), json!(r.version as i64));
    m.insert("supersedes".into(), json!(r.supersedes));
    // Absent when the rubric has none, so a document written before context existed and one
    // written without it read the same way.
    if let Some(c) = &r.context {
        m.insert("context".into(), json!(c));
    }
    // An integer like every other flag here: `fbool` reads a stored boolean as false.
    if r.hide_expected {
        m.insert("hide_expected".into(), json!(1));
    }
    Ok(m)
}

pub(crate) fn get_rubric(rest: &Rest, project: Option<&str>, id: &str) -> Result<Option<Rubric>> {
    let r = rest
        .get_doc("rubrics", id)?
        .as_ref()
        .map(rubric_from)
        .transpose()?;
    Ok(crate::scope::keep(project, r, |r| {
        Some(r.project_id.as_str())
    }))
}

pub(crate) fn list_rubrics(rest: &Rest, project: &str) -> Result<Vec<Rubric>> {
    let filters: Vec<(&str, &str, Value)> = vec![("project_id", "EQUAL", json!(project))];
    let docs = rest.query("rubrics", &filters, Some(("created_at", true)), None)?;
    docs.iter().map(rubric_from).collect()
}

fn rubric_from(m: &Fields) -> Result<Rubric> {
    let dims = freq(m, "dimensions")?;
    Ok(Rubric {
        id: freq(m, "id")?,
        project_id: freq(m, "project_id")?,
        name: freq(m, "name")?,
        dimensions: serde_json::from_str(&dims)?,
        threshold: ff64(m, "threshold").unwrap_or(0.7),
        created_at: parse_ts(&freq(m, "created_at")?)?,
        // Absent means generation 1, the same reading `Rubric`'s serde default takes.
        version: fi64(m, "version").unwrap_or(1).max(1) as u32,
        supersedes: fstr(m, "supersedes"),
        context: fstr(m, "context"),
        hide_expected: fbool(m, "hide_expected"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Through the typed wire encoding and back, since that is where a flag's type is decided. The
    /// emulator-gated conformance suite covers the same round trip against a real server.
    #[test]
    fn hide_expected_survives_the_document_encoding_and_absent_is_false() {
        for hide in [true, false] {
            let mut r: Rubric = serde_json::from_value(json!({
                "name": "triage", "dimensions": [], "threshold": 0.7
            }))
            .expect("rubric literal");
            r.hide_expected = hide;
            let m = fields(&r).expect("fields");
            assert_eq!(m.contains_key("hide_expected"), hide, "omitted when false");
            let doc = json!({ "fields": encode_fields(&m) });
            let back = rubric_from(&decode_doc(&doc)).expect("decode");
            assert_eq!(back.hide_expected, hide);
        }
    }
}
