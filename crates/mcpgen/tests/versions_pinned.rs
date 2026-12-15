//! Every version a rendered project installs is the one `VERSIONS.toml` pins: in `package.json` and
//! the lockfile's resolved tree, and in `pyproject.toml`'s requirements; and every pin says where
//! and when it was read.

use serde_json::Value;

use lighttrack_mcpgen::render::{render, Lang};
use lighttrack_mcpgen::versions::{pinned, pins};
use lighttrack_mcpgen::Plan;

const PLAN: &str = include_str!("../../../fixtures/mcp/petstore.plan.json");

fn rendered_text(lang: Lang, path: &str) -> String {
    let plan: Plan = serde_json::from_str(PLAN).expect("plan parses");
    let files = render(&plan, lang).expect("renders");
    let f = files.iter().find(|f| f.path == path).expect("rendered");
    f.contents.clone()
}

fn rendered(path: &str) -> Value {
    serde_json::from_str(&rendered_text(Lang::TypeScript, path)).expect("JSON")
}

/// Every requirement in the rendered `pyproject.toml` (build system, runtime, the `test` extra) as
/// `(name, exact version)`, with any `[extra]` dropped from the name; a requirement without `==`
/// fails the test.
fn python_requirements() -> Vec<(String, String)> {
    let doc: toml::Table =
        toml::from_str(&rendered_text(Lang::Python, "pyproject.toml")).expect("TOML");
    let list = |v: &toml::Value| -> Vec<String> {
        v.as_array()
            .expect("an array")
            .iter()
            .map(|x| x.as_str().expect("a string").to_string())
            .collect()
    };
    let mut reqs = list(&doc["build-system"]["requires"]);
    reqs.extend(list(&doc["project"]["dependencies"]));
    reqs.extend(list(&doc["project"]["optional-dependencies"]["test"]));
    reqs.iter()
        .map(|r| {
            let (name, version) = r
                .split_once("==")
                .unwrap_or_else(|| panic!("`{r}` is not an exact pin"));
            let name = name.split_once('[').map_or(name, |(n, _)| n);
            (name.trim().to_string(), version.trim().to_string())
        })
        .collect()
}

#[test]
fn pyproject_carries_exactly_the_pinned_versions() {
    let reqs = python_requirements();
    for (name, version) in &reqs {
        let want = pinned("pypi", name).unwrap_or_else(|| panic!("{name} has no pypi pin"));
        assert_eq!(version, &want, "pyproject.toml {name}");
    }
    assert_eq!(reqs.len(), 9);
    let readme = rendered_text(Lang::Python, "README.md");
    let inspector = pinned("npm", "@modelcontextprotocol/inspector").expect("inspector pin");
    assert!(readme.contains(&format!("@modelcontextprotocol/inspector@{inspector} ")));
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
    assert_eq!(seen, 12);
    assert_eq!(lock["name"], pkg["name"]);
    let inspector = pinned("npm", "@modelcontextprotocol/inspector").expect("inspector pin");
    assert!(pkg["scripts"]["inspect"]
        .as_str()
        .is_some_and(|s| s.contains(&format!("@modelcontextprotocol/inspector@{inspector} "))));
}

#[test]
fn every_pin_records_its_url_and_read_date_and_every_runtime_pin_is_used_or_explained() {
    let pkg = rendered("package.json");
    let py = python_requirements();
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
        if p.ecosystem == "pypi" && matches!(p.role.as_str(), "runtime" | "dev") {
            assert!(
                py.iter().any(|(name, _)| name == &p.name)
                    || p.note.as_deref().is_some_and(|n| n.contains("Not used")),
                "{} is pinned as {} but the Python template neither installs it nor says why",
                p.name,
                p.role
            );
        }
    }
}
