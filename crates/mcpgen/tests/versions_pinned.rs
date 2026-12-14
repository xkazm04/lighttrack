//! Every version a rendered project installs is the one `VERSIONS.toml` pins, in `package.json`
//! and in the lockfile's resolved tree; and every pin says where and when it was read.

use serde_json::Value;

use lighttrack_mcpgen::render::{render, Lang};
use lighttrack_mcpgen::versions::{pinned, pins};
use lighttrack_mcpgen::Plan;

const PLAN: &str = include_str!("../../../fixtures/mcp/petstore.plan.json");

fn rendered(path: &str) -> Value {
    let plan: Plan = serde_json::from_str(PLAN).expect("plan parses");
    let files = render(&plan, Lang::TypeScript).expect("renders");
    let f = files.iter().find(|f| f.path == path).expect("rendered");
    serde_json::from_str(&f.contents).expect("JSON")
}

#[test]
fn package_json_and_the_lockfile_carry_exactly_the_pinned_versions() {
    let pkg = rendered("package.json");
    let lock = rendered("package-lock.json");
    let mut seen = 0;
    for section in ["dependencies", "devDependencies"] {
        for (name, v) in pkg[section].as_object().expect(section) {
            let want = pinned("npm", name).unwrap_or_else(|| panic!("{name} has no npm pin"));
            assert_eq!(
                v.as_str(),
                Some(want.as_str()),
                "package.json {section}.{name}"
            );
            assert_eq!(
                lock["packages"][""][section][name].as_str(),
                Some(want.as_str()),
                "lockfile root {section}.{name}"
            );
            assert_eq!(
                lock["packages"][format!("node_modules/{name}")]["version"].as_str(),
                Some(want.as_str()),
                "lockfile resolved {name}"
            );
            seen += 1;
        }
    }
    assert_eq!(seen, 10);
    assert_eq!(lock["name"], pkg["name"]);
    let inspector = pinned("npm", "@modelcontextprotocol/inspector").expect("inspector pin");
    assert!(pkg["scripts"]["inspect"]
        .as_str()
        .is_some_and(|s| s.contains(&format!("@modelcontextprotocol/inspector@{inspector} "))));
}

#[test]
fn every_pin_records_its_url_and_read_date_and_every_runtime_pin_is_used_or_explained() {
    let pkg = rendered("package.json");
    for p in pins().expect("VERSIONS.toml parses") {
        assert!(p.url.starts_with("https://"), "{} has no url", p.name);
        assert_eq!(p.read_on.len(), 10, "{}: read_on is YYYY-MM-DD", p.name);
        if p.ecosystem == "npm" && matches!(p.role.as_str(), "runtime" | "dev") {
            let used = pkg["dependencies"].get(&p.name).is_some()
                || pkg["devDependencies"].get(&p.name).is_some();
            assert!(
                used || p.note.as_deref().is_some_and(|n| n.contains("Not used")),
                "{} is pinned as {} but the template neither installs it nor says why",
                p.name,
                p.role
            );
        }
    }
}
