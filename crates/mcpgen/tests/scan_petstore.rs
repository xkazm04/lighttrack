//! The petstore fixture scans to a golden inventory and plans to a golden plan, byte for byte, and
//! twice in a row. Regenerate after a deliberate change with `LIGHTTRACK_UPDATE_MCP_GOLDEN=1`.

use std::path::PathBuf;

use lighttrack_mcpgen::openapi::scan;
use lighttrack_mcpgen::plan::heuristics::propose;
use lighttrack_mcpgen::Paging;

fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/mcp")
}

fn pretty<T: serde::Serialize>(v: &T) -> String {
    serde_json::to_string_pretty(v).expect("serialize") + "\n"
}

/// Compare `got` with the golden file, or rewrite it when asked to.
fn golden(name: &str, got: &str) {
    let path = fixtures().join(name);
    if std::env::var("LIGHTTRACK_UPDATE_MCP_GOLDEN").as_deref() == Ok("1") {
        std::fs::write(&path, got).expect("write golden");
        return;
    }
    let want = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("{name}: {e} (regenerate with LIGHTTRACK_UPDATE_MCP_GOLDEN=1)"))
        .replace("\r\n", "\n");
    assert_eq!(got, want, "{name} drifted from its golden file");
}

fn scan_text() -> String {
    std::fs::read_to_string(fixtures().join("petstore.openapi.yaml")).expect("fixture")
}

#[test]
fn petstore_scans_to_the_golden_inventory_byte_stably() {
    let text = scan_text();
    let a = pretty(&scan(&text, "fixtures/mcp/petstore.openapi.yaml", "openapi").unwrap());
    let b = pretty(&scan(&text, "fixtures/mcp/petstore.openapi.yaml", "openapi").unwrap());
    assert_eq!(a, b, "two scans of one document differ");
    golden("petstore.inventory.json", &a);
}

#[test]
fn petstore_plans_to_the_golden_plan() {
    let inv = scan(
        &scan_text(),
        "fixtures/mcp/petstore.openapi.yaml",
        "openapi",
    )
    .unwrap();
    let plan = propose(&inv);
    golden("petstore.plan.json", &pretty(&plan));
    golden("catalog.petstore.json", &pretty(&plan.to_catalog()));

    let excluded: Vec<(&str, &str)> = plan
        .excluded
        .iter()
        .map(|e| (e.operation.as_str(), e.rule.as_str()))
        .collect();
    assert!(
        excluded.contains(&("createApiKey", "MF-SEC-01")),
        "{excluded:?}"
    );
    assert!(
        excluded.contains(&("getLegacyPhoto", "deprecated")),
        "{excluded:?}"
    );
    let find = plan
        .tools
        .iter()
        .find(|t| t.name == "petstore_find_pets")
        .expect("find tool");
    assert!(matches!(find.paging, Paging::Cursor { .. }));
    assert_eq!(
        find.input_schema["properties"]["limit"]["default"], 50,
        "an upstream default of 100 is clamped to the MF-PAGE-01 ceiling"
    );
    let delete = plan
        .tools
        .iter()
        .find(|t| t.name == "petstore_delete_pet")
        .expect("delete tool");
    assert_eq!(delete.annotations.destructive, Some(true));
    assert_eq!(delete.annotations.read_only, Some(false));
    assert_eq!(
        lighttrack_mcpgen::lint::error_count(&plan.findings),
        0,
        "{:#?}",
        plan.findings
    );
    assert!(
        plan.resources
            .iter()
            .any(|r| r.uri_template == "petstore://pets/{petId}"),
        "{:?}",
        plan.resources
    );
}
