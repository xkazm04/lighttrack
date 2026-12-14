//! Dogfood: LightTrack's own OpenAPI document (generated from `lighttrack-contract`) scans and plans
//! under the same rules a user's API does. The secret-minting `create_key` must be excluded, every
//! paged endpoint must page by cursor, no tool name may break `MF-NAME-01`, and every mutating
//! endpoint must come out with `readOnlyHint: false`.

use lighttrack_mcpgen::openapi::scan_value;
use lighttrack_mcpgen::plan::heuristics::propose;
use lighttrack_mcpgen::Paging;

#[test]
fn lighttrack_plans_itself_under_the_rules() {
    let doc = lighttrack_contract::openapi::document("test", &|_| None);
    let inv = scan_value(&doc, "test-digest", "/openapi.json", "lighttrack").expect("scan");
    assert_eq!(inv.service.name, "lighttrack");
    let plan = propose(&inv);

    let excluded = |id: &str| plan.excluded.iter().find(|e| e.operation == id);
    let key = excluded("create_key").expect("create_key must be excluded");
    assert_eq!(key.rule, "MF-SEC-01");
    assert!(!plan.tools.iter().any(|t| t.operation == "create_key"));

    for e in lighttrack_contract::endpoints() {
        let tool = plan.tools.iter().find(|t| t.operation == e.id);
        if e.paged && e.deprecated.is_none() {
            if let Some(t) = tool {
                assert!(
                    matches!(t.paging, Paging::Cursor { .. }),
                    "{} is paged in the contract but planned as {:?}",
                    e.id,
                    t.paging
                );
            }
        }
        if e.mutating {
            if let Some(t) = tool {
                assert_eq!(
                    t.annotations.read_only,
                    Some(false),
                    "{} mutates, so readOnlyHint must be false",
                    e.id
                );
            }
        }
    }
    let paged_planned = lighttrack_contract::endpoints()
        .filter(|e| e.paged && plan.tools.iter().any(|t| t.operation == e.id))
        .count();
    assert!(
        paged_planned > 5,
        "too few paged endpoints planned: {paged_planned}"
    );

    let name_errors: Vec<_> = plan
        .findings
        .iter()
        .filter(|f| f.rule == "MF-NAME-01" && f.is_error())
        .collect();
    assert!(name_errors.is_empty(), "{name_errors:#?}");
}
