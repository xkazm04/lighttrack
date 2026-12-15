//! A server's tool catalog: what an MCP `tools/list` answered, normalised into one file shape
//! (`lighttrack-tool-catalog/1`) that a benchmark target carries inline.
//!
//! Inline, not by reference, on purpose: the spec digest covers the target, so editing a tool's
//! description is a different measurement and a baseline recorded against the old wording is not
//! silently paired with the new one. The wire names here are snake_case (`input_schema`,
//! `read_only`); [`ToolCatalog::from_tools_list`] is the one place MCP's camelCase is read.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// The `schema` value every catalog file carries.
pub const TOOL_CATALOG_SCHEMA: &str = "lighttrack-tool-catalog/1";

/// The server a catalog was captured from.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ToolServer {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
}

/// MCP's four behaviour hints. `None` is "the server did not say", which is a different fact from
/// `false` and is what `MF-ANNOT-01` refuses: a client must not have to guess whether a tool deletes.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolAnnotations {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read_only: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub destructive: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idempotent: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub open_world: Option<bool>,
}

/// What executing a tool may do, read from its annotations with MCP's defaults (`readOnlyHint`
/// false, `destructiveHint` true when absent): an unannotated tool is destructive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolEffect {
    Read,
    /// A write the server declares non-destructive (`destructiveHint: false`).
    Write,
    Destructive,
}

impl ToolAnnotations {
    /// The tool's effect under MCP's defaults. The lane-2 harness executes `Read`, never
    /// `Destructive`, and `Write` only against a declared sandbox (D61).
    pub fn effect(&self) -> ToolEffect {
        if self.read_only == Some(true) {
            ToolEffect::Read
        } else if self.destructive == Some(false) {
            ToolEffect::Write
        } else {
            ToolEffect::Destructive
        }
    }

    /// True when all four hints are stated.
    pub fn is_complete(&self) -> bool {
        self.read_only.is_some()
            && self.destructive.is_some()
            && self.idempotent.is_some()
            && self.open_world.is_some()
    }

    fn from_mcp(v: &Value) -> ToolAnnotations {
        let b = |k: &str| v.get(k).and_then(Value::as_bool);
        ToolAnnotations {
            read_only: b("readOnlyHint"),
            destructive: b("destructiveHint"),
            idempotent: b("idempotentHint"),
            open_world: b("openWorldHint"),
        }
    }
}

/// One tool, as a model sees it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolDef {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default)]
    pub description: String,
    #[serde(default = "empty_object_schema")]
    pub input_schema: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_schema: Option<Value>,
    #[serde(default)]
    pub annotations: ToolAnnotations,
}

fn empty_object_schema() -> Value {
    json!({ "type": "object" })
}

impl ToolDef {
    /// The OpenAI chat-completions `tools[]` entry for this tool. The title is not sent: the model
    /// reads `description`, and a title the API has no field for would be invented text.
    pub fn to_openai_function(&self) -> Value {
        json!({
            "type": "function",
            "function": {
                "name": self.name,
                "description": self.description,
                "parameters": self.input_schema,
            }
        })
    }

    fn from_mcp(v: &Value) -> Result<ToolDef, String> {
        let name = v
            .get("name")
            .and_then(Value::as_str)
            .filter(|n| !n.trim().is_empty())
            .ok_or_else(|| "a tool has no `name`".to_string())?;
        let s = |k: &str| v.get(k).and_then(Value::as_str).map(str::to_string);
        Ok(ToolDef {
            name: name.to_string(),
            title: s("title").or_else(|| {
                v.pointer("/annotations/title")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            }),
            description: s("description").unwrap_or_default(),
            input_schema: v
                .get("inputSchema")
                .or_else(|| v.get("input_schema"))
                .cloned()
                .unwrap_or_else(empty_object_schema),
            output_schema: v
                .get("outputSchema")
                .or_else(|| v.get("output_schema"))
                .cloned(),
            annotations: v
                .get("annotations")
                .map(ToolAnnotations::from_mcp)
                .unwrap_or_default(),
        })
    }
}

/// A captured `tools/list`, plus where it came from.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolCatalog {
    pub schema: String,
    #[serde(default)]
    pub server: ToolServer,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub protocol_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub captured_at: Option<String>,
    pub tools: Vec<ToolDef>,
}

impl ToolCatalog {
    /// Parse a catalog file, refusing one that is not `lighttrack-tool-catalog/1` or that names a
    /// tool twice (a model given two tools of one name cannot be scored on which it chose).
    pub fn parse(v: &Value) -> Result<ToolCatalog, String> {
        let schema = v.get("schema").and_then(Value::as_str).unwrap_or("");
        if schema != TOOL_CATALOG_SCHEMA {
            return Err(format!(
                "not a tool catalog: `schema` is `{schema}`, expected `{TOOL_CATALOG_SCHEMA}` \
                 (convert a raw tools/list with `lt mcp lint --catalog <raw> --write <file>`)"
            ));
        }
        let cat: ToolCatalog = serde_json::from_value(v.clone()).map_err(|e| e.to_string())?;
        cat.check()?;
        Ok(cat)
    }

    /// Wrap a raw MCP `tools/list` result (`{"tools": [...]}`, or the bare array) as a catalog.
    pub fn from_tools_list(raw: &Value, server: ToolServer) -> Result<ToolCatalog, String> {
        let tools = raw
            .get("tools")
            .or_else(|| raw.pointer("/result/tools"))
            .unwrap_or(raw)
            .as_array()
            .ok_or_else(|| "a tools/list result has a `tools` array".to_string())?
            .iter()
            .map(ToolDef::from_mcp)
            .collect::<Result<Vec<_>, _>>()?;
        let cat = ToolCatalog {
            schema: TOOL_CATALOG_SCHEMA.to_string(),
            server,
            protocol_version: None,
            captured_at: None,
            tools,
        };
        cat.check()?;
        Ok(cat)
    }

    fn check(&self) -> Result<(), String> {
        let mut seen = std::collections::BTreeSet::new();
        for t in &self.tools {
            if !seen.insert(t.name.as_str()) {
                return Err(format!("tool `{}` is listed twice", t.name));
            }
        }
        Ok(())
    }

    pub fn tool(&self, name: &str) -> Option<&ToolDef> {
        self.tools.iter().find(|t| t.name == name)
    }

    /// The tool names, sorted — the identity of *which* tools exist, without their wording. The
    /// attempt ledger's family key uses this, so rewording a description stays one family.
    pub fn sorted_names(&self) -> Vec<String> {
        let mut names: Vec<String> = self.tools.iter().map(|t| t.name.clone()).collect();
        names.sort();
        names
    }

    /// The OpenAI `tools` array for the whole catalog, in listing order.
    pub fn openai_tools(&self) -> Value {
        Value::Array(self.tools.iter().map(ToolDef::to_openai_function).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw() -> Value {
        json!({ "tools": [
            { "name": "pets_find", "title": "Find pets", "description": "Find pets by status.",
              "inputSchema": { "type": "object", "properties": { "status": { "type": "string" } } },
              "annotations": { "readOnlyHint": true, "destructiveHint": false,
                               "idempotentHint": true, "openWorldHint": true } },
            { "name": "pets_delete", "description": "Delete a pet.",
              "inputSchema": { "type": "object" } }
        ]})
    }

    #[test]
    fn a_raw_tools_list_becomes_a_catalog_and_round_trips() {
        let cat = ToolCatalog::from_tools_list(&raw(), ToolServer::default()).unwrap();
        assert_eq!(cat.tools.len(), 2);
        assert!(cat.tools[0].annotations.is_complete());
        assert!(
            !cat.tools[1].annotations.is_complete(),
            "unstated is not false"
        );
        let back = ToolCatalog::parse(&serde_json::to_value(&cat).unwrap()).unwrap();
        assert_eq!(back, cat);
        assert_eq!(cat.sorted_names(), vec!["pets_delete", "pets_find"]);
    }

    #[test]
    fn the_openai_shape_carries_name_description_and_parameters() {
        let cat = ToolCatalog::from_tools_list(&raw(), ToolServer::default()).unwrap();
        let f = cat.tools[0].to_openai_function();
        assert_eq!(f["type"], "function");
        assert_eq!(f["function"]["name"], "pets_find");
        assert_eq!(f["function"]["parameters"]["type"], "object");
        assert!(f["function"].get("title").is_none());
    }

    #[test]
    fn a_wrong_schema_and_a_duplicate_name_are_refused() {
        let e = ToolCatalog::parse(&json!({ "schema": "x", "tools": [] })).unwrap_err();
        assert!(e.contains("lighttrack-tool-catalog/1"), "{e}");
        let dup = json!({ "tools": [{ "name": "a" }, { "name": "a" }] });
        let e = ToolCatalog::from_tools_list(&dup, ToolServer::default()).unwrap_err();
        assert!(e.contains("twice"), "{e}");
    }
}
