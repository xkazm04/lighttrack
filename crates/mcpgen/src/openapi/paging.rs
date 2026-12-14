//! Recognising how a list operation pages, from its parameter and response names.

use serde_json::Value;

use crate::inventory::{OpParam, Paging};

const CURSOR_PARAMS: &[&str] = &[
    "cursor",
    "page_token",
    "pageToken",
    "next_token",
    "nextToken",
    "after",
    "starting_after",
    "continuation",
    "continuation_token",
];
const OFFSET_PARAMS: &[&str] = &["offset", "skip", "start"];
const PAGE_PARAMS: &[&str] = &["page", "page_number", "pageNumber"];
const NEXT_FIELDS: &[&str] = &[
    "next_cursor",
    "nextCursor",
    "next_page_token",
    "nextPageToken",
    "next",
    "cursor",
];

/// The paging style a GET operation uses, judged from its query parameters; the field the next
/// cursor comes back in is read from the response schema when it names one.
pub(crate) fn detect(method: &str, params: &[OpParam], response: Option<&Value>) -> Paging {
    if method != "GET" {
        return Paging::None;
    }
    let query = |names: &[&str]| {
        params
            .iter()
            .find(|p| p.location == "query" && names.contains(&p.name.as_str()))
            .map(|p| p.name.clone())
    };
    if let Some(param) = query(CURSOR_PARAMS) {
        return Paging::Cursor {
            param,
            next: next_field(response),
        };
    }
    if let Some(param) = query(OFFSET_PARAMS) {
        return Paging::Offset { param };
    }
    if let Some(param) = query(PAGE_PARAMS) {
        return Paging::Page { param };
    }
    Paging::None
}

fn next_field(response: Option<&Value>) -> Option<String> {
    let props = response?.get("properties")?.as_object()?;
    NEXT_FIELDS
        .iter()
        .find(|f| props.contains_key(**f))
        .map(|f| f.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn q(name: &str) -> OpParam {
        OpParam {
            name: name.into(),
            location: "query".into(),
            required: false,
            schema: json!({ "type": "string" }),
            description: None,
        }
    }

    #[test]
    fn cursor_offset_and_page_are_told_apart() {
        let resp = json!({ "properties": { "items": {}, "next_cursor": {} } });
        assert_eq!(
            detect("GET", &[q("cursor")], Some(&resp)),
            Paging::Cursor {
                param: "cursor".into(),
                next: Some("next_cursor".into())
            }
        );
        assert_eq!(
            detect("GET", &[q("offset"), q("limit")], None),
            Paging::Offset {
                param: "offset".into()
            }
        );
        assert_eq!(
            detect("GET", &[q("page")], None),
            Paging::Page {
                param: "page".into()
            }
        );
        assert_eq!(detect("POST", &[q("cursor")], None), Paging::None);
        assert_eq!(detect("GET", &[q("status")], None), Paging::None);
    }
}
