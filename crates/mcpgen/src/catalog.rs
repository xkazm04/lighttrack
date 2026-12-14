//! Reading a tool catalog from whatever the user has: a `lighttrack-tool-catalog/1` file, or a raw
//! `tools/list` answer (the Inspector's `--method tools/list` output, or a JSON-RPC envelope).

use serde_json::Value;

use lighttrack_core::{ToolCatalog, ToolServer, TOOL_CATALOG_SCHEMA};

/// Accept either shape: a catalog file is parsed strictly, anything else is read as `tools/list`.
pub fn read_any(v: &Value, server: ToolServer) -> Result<ToolCatalog, String> {
    match v.get("schema").and_then(Value::as_str) {
        Some(TOOL_CATALOG_SCHEMA) => ToolCatalog::parse(v),
        Some(other) => Err(format!(
            "`schema` is `{other}`; a tool catalog is `{TOOL_CATALOG_SCHEMA}` or a raw tools/list"
        )),
        None => ToolCatalog::from_tools_list(v, server),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_jsonrpc_envelope_a_bare_result_and_a_catalog_all_read() {
        let envelope =
            json!({ "jsonrpc": "2.0", "id": 1, "result": { "tools": [{ "name": "a" }] } });
        let bare = json!({ "tools": [{ "name": "a" }] });
        let a = read_any(&envelope, ToolServer::default()).unwrap();
        let b = read_any(&bare, ToolServer::default()).unwrap();
        assert_eq!(a, b);
        let file = serde_json::to_value(&a).unwrap();
        assert_eq!(read_any(&file, ToolServer::default()).unwrap(), a);
        assert!(read_any(
            &json!({ "schema": "lighttrack-mcp-plan/1" }),
            ToolServer::default()
        )
        .is_err());
    }
}
