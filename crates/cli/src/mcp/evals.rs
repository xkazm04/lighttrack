//! `lt mcp evals init | check`: lay out a tool-use suite from a catalog, and refuse one that is not
//! ready to gate anything. Files in, files out; no API call.

use std::path::{Component, Path, PathBuf};

use anyhow::{anyhow, Context, Result};

use lighttrack_mcpgen::evals::{self, SkeletonOptions};
use lighttrack_mcpgen::lint::error_count;
use lighttrack_mcpgen::{Plan, ToolServer};

use crate::init::files::{write_file, Outcome};

pub(super) struct InitArgs<'a> {
    pub(super) catalog: &'a str,
    pub(super) out: &'a str,
    pub(super) seed: u64,
    pub(super) holdout: f64,
    pub(super) plan: Option<&'a str>,
    pub(super) force: bool,
    /// Also write `results.yml`, lane 2's spec (M8).
    pub(super) results: bool,
}

/// `to` relative to the directory `from`, with `/` separators, so the spec stays portable when
/// committed. Falls back to `to` as given when the two share no root (another drive).
fn relative(from: &Path, to: &Path) -> String {
    let (Ok(a), Ok(b)) = (from.canonicalize(), to.canonicalize()) else {
        return to.to_string_lossy().replace('\\', "/");
    };
    let (ac, bc): (Vec<Component>, Vec<Component>) =
        (a.components().collect(), b.components().collect());
    let common = ac.iter().zip(&bc).take_while(|(x, y)| x == y).count();
    if common == 0 {
        return to.to_string_lossy().replace('\\', "/");
    }
    let mut p = PathBuf::new();
    for _ in common..ac.len() {
        p.push("..");
    }
    for c in &bc[common..] {
        p.push(c.as_os_str());
    }
    p.to_string_lossy().replace('\\', "/")
}

pub(super) fn init(a: &InitArgs) -> Result<()> {
    if !(0.0..1.0).contains(&a.holdout) {
        anyhow::bail!("--holdout must be at least 0 and below 1");
    }
    let raw = super::read_json(a.catalog)?;
    let mut cat = lighttrack_mcpgen::catalog::read_any(
        &raw,
        ToolServer {
            name: String::new(),
            version: None,
        },
    )
    .map_err(|e| anyhow!("{}: {e}", a.catalog))?;
    if cat.tools.is_empty() {
        anyhow::bail!("{}: the catalog lists no tools", a.catalog);
    }
    if cat.server.name.trim().is_empty() {
        // A raw tools/list carries no server name; the file's stem is the best stand-in for ids.
        cat.server.name = Path::new(a.catalog)
            .file_stem()
            .map_or_else(|| "server".into(), |s| s.to_string_lossy().into_owned());
    }
    let workflows = match a.plan {
        Some(p) => {
            let plan: Plan = serde_json::from_value(super::read_json(p)?)
                .with_context(|| format!("{p} is not a plan"))?;
            plan.workflows
                .into_iter()
                .map(|w| (w.name, w.tools))
                .collect()
        }
        None => Vec::new(),
    };
    let out = Path::new(a.out);
    std::fs::create_dir_all(out).with_context(|| format!("creating {}", out.display()))?;
    let sk = evals::init(
        &cat,
        &SkeletonOptions {
            seed: a.seed,
            holdout: a.holdout,
            workflows,
            tools_file: relative(out, Path::new(a.catalog)),
        },
    );
    let held = sk.cases.iter().filter(|c| c["holdout"] == true).count();
    let mut files = vec![
        ("cases.jsonl", sk.cases_jsonl()),
        ("lighttrack.yml", sk.spec_yaml.clone()),
        ("README.md", sk.readme.clone()),
    ];
    if a.results {
        files.push(("results.yml", sk.results_yaml.clone()));
    }
    for (name, text) in files {
        let path = out.join(name);
        let what = match write_file(&path, &text, a.force)
            .with_context(|| format!("writing {}", path.display()))?
        {
            Outcome::Created => "created",
            Outcome::Overwritten => "overwritten",
            Outcome::Skipped => "exists, kept (use --force to replace)",
        };
        println!("{}: {what}", path.display());
    }
    println!(
        "{} case slots ({held} held out) for {} tools. Write every TODO, then: lt mcp evals check {}",
        sk.cases.len(),
        cat.tools.len(),
        out.join("lighttrack.yml").display()
    );
    Ok(())
}

pub(super) fn check(spec: &str, holdout: f64) -> Result<()> {
    let suite = evals::load_suite(Path::new(spec)).map_err(|e| anyhow!("{spec}: {e}"))?;
    let findings = evals::check(&suite, holdout);
    println!(
        "{spec}: {} cases over {} tools",
        suite.cases.len(),
        suite.catalog.tools.len()
    );
    super::lint::print(&findings);
    if error_count(&findings) > 0 {
        std::process::exit(1);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::relative;

    #[test]
    fn a_sibling_and_a_nested_catalog_get_portable_relative_paths() {
        let base = std::env::temp_dir().join(format!("lt-evals-rel-{}", std::process::id()));
        let out = base.join("evals").join("mcp");
        std::fs::create_dir_all(&out).unwrap();
        std::fs::write(out.join("tools.json"), "{}").unwrap();
        std::fs::write(base.join("cat.json"), "{}").unwrap();
        assert_eq!(relative(&out, &out.join("tools.json")), "tools.json");
        assert_eq!(relative(&out, &base.join("cat.json")), "../../cat.json");
        let _ = std::fs::remove_dir_all(&base);
    }
}
