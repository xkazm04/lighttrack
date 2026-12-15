//! Every `MF-*` rule has a must-fail fixture under `fixtures/mcp/lint/`, and each fixture differs
//! from a clean one by the one defect the rule exists to catch. The clean catalog lints with no
//! findings at all, so a rule that starts firing on good input is caught here too.

use std::path::PathBuf;

use lighttrack_mcpgen::lint::{error_count, lint_value, FileKind};
use lighttrack_mcpgen::Severity;

fn load(name: &str) -> serde_json::Value {
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/mcp/lint")
        .join(name);
    serde_json::from_str(&std::fs::read_to_string(&p).expect("fixture")).expect("json")
}

/// `(fixture, rule, severity it must fire at)`.
const MUST_FAIL: &[(&str, &str, Severity)] = &[
    ("name01.catalog.json", "MF-NAME-01", Severity::Error),
    ("name02.catalog.json", "MF-NAME-02", Severity::Warn),
    ("name02.plan.json", "MF-NAME-02", Severity::Error),
    ("desc01.catalog.json", "MF-DESC-01", Severity::Error),
    ("desc02.catalog.json", "MF-DESC-02", Severity::Warn),
    ("schema01.catalog.json", "MF-SCHEMA-01", Severity::Warn),
    ("annot01.catalog.json", "MF-ANNOT-01", Severity::Error),
    ("page01.catalog.json", "MF-PAGE-01", Severity::Warn),
    ("out01.catalog.json", "MF-OUT-01", Severity::Warn),
    ("sec01.plan.json", "MF-SEC-01", Severity::Error),
    ("sec02.plan.json", "MF-SEC-02", Severity::Error),
];

#[test]
fn every_rule_fires_on_its_fixture() {
    for (file, rule, sev) in MUST_FAIL {
        let (_, findings) = lint_value(&load(file)).unwrap_or_else(|e| panic!("{file}: {e}"));
        assert!(
            findings
                .iter()
                .any(|f| f.rule == *rule && f.severity == *sev),
            "{file}: expected {rule} at {sev:?}, got {findings:#?}"
        );
        let others: Vec<_> = findings
            .iter()
            .filter(|f| f.rule != *rule && f.rule != "MF-CRUD-01")
            .collect();
        assert!(
            others.is_empty(),
            "{file}: only {rule} should fire, also got {others:#?}"
        );
    }
}

#[test]
fn every_rule_has_a_fixture() {
    let rules = [
        "MF-NAME-01",
        "MF-NAME-02",
        "MF-DESC-01",
        "MF-DESC-02",
        "MF-SCHEMA-01",
        "MF-ANNOT-01",
        "MF-PAGE-01",
        "MF-OUT-01",
        "MF-SEC-01",
        "MF-SEC-02",
    ];
    for r in rules {
        assert!(
            MUST_FAIL.iter().any(|(_, rule, _)| *rule == r),
            "{r} has no must-fail fixture"
        );
    }
}

#[test]
fn the_clean_catalog_is_clean_and_files_are_told_apart_by_schema() {
    let (kind, findings) = lint_value(&load("clean.catalog.json")).unwrap();
    assert_eq!(kind, FileKind::Catalog);
    assert!(findings.is_empty(), "{findings:#?}");
    let (kind, findings) = lint_value(&load("sec01.plan.json")).unwrap();
    assert_eq!(kind, FileKind::Plan);
    assert!(error_count(&findings) > 0);
    let e = lint_value(&serde_json::json!({ "schema": "nope" })).unwrap_err();
    assert!(e.contains("lighttrack-tool-catalog/1"), "{e}");
}

/// D65: `MF-SEC-02` reads inbound authentication. Upstream credentials (`server.auth`) no longer
/// silence it; declaring `server.oauth` does, and so does stdio.
#[test]
fn mf_sec_02_reads_inbound_auth_not_upstream_credentials() {
    let sec02 = |plan: &serde_json::Value| {
        let (_, findings) = lint_value(plan).unwrap();
        findings.iter().filter(|f| f.rule == "MF-SEC-02").count()
    };
    let base = load("sec02.plan.json");
    let mutating = sec02(&base);
    assert!(mutating > 0);

    let mut upstream = base.clone();
    upstream["server"]["auth"] = serde_json::json!([
        { "id": "api_key", "kind": "api_key", "in": "header", "name": "api_key", "env": "PETSTORE_API_KEY" }
    ]);
    assert_eq!(
        sec02(&upstream),
        mutating,
        "upstream credentials must not count"
    );

    let mut oauth = upstream.clone();
    oauth["server"]["oauth"] = serde_json::json!({ "scopes": ["petstore"] });
    assert_eq!(sec02(&oauth), 0);

    let mut stdio = base;
    stdio["server"]["transport"] = serde_json::json!("stdio");
    assert_eq!(sec02(&stdio), 0);
}
