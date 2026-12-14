//! `lt mcp skill install`: write the `lighttrack-mcp-builder` agent skill into a repository.
//!
//! The skill's files are compiled into this binary from `.claude/skills/lighttrack-mcp-builder/`,
//! so there is no second copy to drift: the skill a user installs is the one this build was tested
//! with. A test fails when a file under that directory is not listed here.

use std::path::Path;

use anyhow::{Context, Result};

use crate::init::files::{write_file, Outcome};

pub(crate) const SKILL_NAME: &str = "lighttrack-mcp-builder";

macro_rules! skill_file {
    ($rel:literal) => {
        (
            $rel,
            include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../.claude/skills/lighttrack-mcp-builder/",
                $rel
            )),
        )
    };
}

/// `(path under the skill directory, contents)`.
pub(crate) const FILES: &[(&str, &str)] = &[
    skill_file!("SKILL.md"),
    skill_file!("references/connector.md"),
    skill_file!("references/design-rules.md"),
    skill_file!("references/evals.md"),
    skill_file!("references/inventory.md"),
    skill_file!("references/python.md"),
    skill_file!("references/typescript.md"),
];

pub(super) fn install(dir: &str, force: bool) -> Result<()> {
    let root = Path::new(dir)
        .join(".claude")
        .join("skills")
        .join(SKILL_NAME);
    for (rel, text) in FILES {
        let path = root.join(rel);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("creating {}", parent.display()))?;
        }
        let what = match write_file(&path, text, force)
            .with_context(|| format!("writing {}", path.display()))?
        {
            Outcome::Created => "created",
            Outcome::Overwritten => "overwritten",
            Outcome::Skipped => "exists, kept (use --force to replace)",
        };
        println!("{}: {what}", path.display());
    }
    println!("skill `{SKILL_NAME}` ready: ask your agent to use it, e.g. /{SKILL_NAME} <openapi or server path>");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn skill_dir() -> std::path::PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.claude/skills/lighttrack-mcp-builder")
    }

    fn walk(dir: &Path, base: &Path, out: &mut Vec<String>) {
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(&p, base, out);
            } else {
                let rel = p
                    .strip_prefix(base)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/");
                out.push(rel);
            }
        }
    }

    #[test]
    fn every_file_of_the_skill_is_embedded_and_nothing_else() {
        let mut on_disk = Vec::new();
        walk(&skill_dir(), &skill_dir(), &mut on_disk);
        on_disk.sort();
        let mut embedded: Vec<String> = FILES.iter().map(|(r, _)| r.to_string()).collect();
        embedded.sort();
        assert_eq!(
            on_disk, embedded,
            "list every skill file in FILES (and only those)"
        );
    }

    #[test]
    fn the_frontmatter_follows_the_agent_skills_spec() {
        let skill = FILES[0].1;
        assert!(
            skill.starts_with("---\nname: lighttrack-mcp-builder\n"),
            "name must equal the directory"
        );
        let front = skill.split("\n---\n").next().unwrap();
        let desc_start = front.find("description:").unwrap();
        let desc_end = front.find("argument-hint:").unwrap();
        let desc: String = front[desc_start + "description: >-".len()..desc_end]
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        assert!(desc.len() <= 1024, "description is {} chars", desc.len());
        assert!(
            skill.lines().count() < 500,
            "SKILL.md must stay under 500 lines"
        );
    }

    #[test]
    fn the_hand_written_inventory_example_is_a_valid_inventory() {
        let doc = FILES
            .iter()
            .find(|(r, _)| *r == "references/inventory.md")
            .unwrap()
            .1;
        let json = doc
            .split("```json\n")
            .nth(1)
            .unwrap()
            .split("```")
            .next()
            .unwrap();
        let v: serde_json::Value = serde_json::from_str(json).unwrap();
        let inv: lighttrack_mcpgen::Inventory = serde_json::from_value(v).unwrap();
        assert_eq!(inv.operations.len(), 1);
    }

    #[test]
    fn install_never_overwrites_without_force() {
        let dir = std::env::temp_dir().join(format!("lt-skill-{}", std::process::id()));
        let target = dir.join(".claude/skills/lighttrack-mcp-builder/SKILL.md");
        install(dir.to_str().unwrap(), false).unwrap();
        std::fs::write(&target, "mine").unwrap();
        install(dir.to_str().unwrap(), false).unwrap();
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "mine");
        install(dir.to_str().unwrap(), true).unwrap();
        assert_eq!(std::fs::read_to_string(&target).unwrap(), FILES[0].1);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
