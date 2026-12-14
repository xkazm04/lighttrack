//! Where a spec keeps its cases, and writing an edited list back to the same place.
//!
//! Three homes: `cases:` inline in the YAML spec, a `cases_file` that is JSONL, a `cases_file`
//! that is a JSON array. The edit is rendered in the home's own form and touches as little as it
//! can: a JSONL line that survives is the same bytes, and an inline spec has only its top-level
//! `cases:` block replaced, so every comment and key outside that block is kept.

use std::path::{Path, PathBuf};

use anyhow::{anyhow, bail, Context, Result};
use serde_json::Value;

use super::apply::Plan;

enum Kind {
    /// `cases:` in the spec itself, as the YAML values they were read as (key order kept).
    Inline(Vec<serde_norway::Value>),
    /// One case per line; the surviving lines are written back verbatim.
    Jsonl(PathBuf, Vec<String>),
    JsonArray(PathBuf),
}

pub(crate) struct Home {
    spec_path: PathBuf,
    spec_text: String,
    kind: Kind,
    /// Every case as JSON, in list order: what an edit is planned against.
    pub(crate) cases: Vec<Value>,
}

pub(crate) fn open(spec_path: &str) -> Result<Home> {
    let spec_text =
        std::fs::read_to_string(spec_path).with_context(|| format!("reading spec {spec_path}"))?;
    let doc: serde_norway::Value =
        serde_norway::from_str(&spec_text).with_context(|| format!("spec {spec_path}"))?;
    let (kind, cases) = match (doc.get("cases"), doc.get("cases_file")) {
        (Some(c), None) => {
            let seq = c
                .as_sequence()
                .cloned()
                .ok_or_else(|| anyhow!("`cases` must be a list"))?;
            let json = seq
                .iter()
                .map(serde_json::to_value)
                .collect::<Result<Vec<Value>, _>>()
                .context("reading the spec's cases")?;
            (Kind::Inline(seq), json)
        }
        (None, Some(f)) => {
            let name = f
                .as_str()
                .ok_or_else(|| anyhow!("`cases_file` must be a file path"))?;
            let path = Path::new(spec_path)
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_default()
                .join(name);
            let text = std::fs::read_to_string(&path)
                .with_context(|| format!("reading {}", path.display()))?;
            if text.trim_start().starts_with('[') {
                let cases = serde_json::from_str(&text)
                    .with_context(|| format!("{} is not a JSON array", path.display()))?;
                (Kind::JsonArray(path), cases)
            } else {
                let lines: Vec<String> = text
                    .lines()
                    .filter(|l| !l.trim().is_empty())
                    .map(str::to_string)
                    .collect();
                let cases = lines
                    .iter()
                    .enumerate()
                    .map(|(i, l)| {
                        serde_json::from_str(l)
                            .with_context(|| format!("{} line {}", path.display(), i + 1))
                    })
                    .collect::<Result<Vec<Value>>>()?;
                (Kind::Jsonl(path, lines), cases)
            }
        }
        _ => bail!("the spec must have exactly one of `cases:` and `cases_file:`"),
    };
    Ok(Home {
        spec_path: PathBuf::from(spec_path),
        spec_text,
        kind,
        cases,
    })
}

fn object(pairs: &[(String, Value)]) -> Value {
    Value::Object(pairs.iter().cloned().collect())
}

/// The file to write, its new text, and the case list it then holds (for a check before writing).
pub(crate) fn render(home: &Home, plan: &Plan) -> Result<(PathBuf, String, Vec<Value>)> {
    let kept = |i: &usize| !plan.remove.contains(i);
    let mut cases: Vec<Value> = home
        .cases
        .iter()
        .enumerate()
        .filter(|(i, _)| kept(i))
        .map(|(_, c)| c.clone())
        .collect();
    cases.extend(plan.add.iter().map(|p| object(p)));
    let (path, text) = match &home.kind {
        Kind::Jsonl(path, lines) => {
            let mut out: Vec<String> = lines
                .iter()
                .enumerate()
                .filter(|(i, _)| kept(i))
                .map(|(_, l)| l.clone())
                .collect();
            for p in &plan.add {
                out.push(serde_json::to_string(&object(p))?);
            }
            (path.clone(), out.join("\n") + "\n")
        }
        Kind::JsonArray(path) => (path.clone(), serde_json::to_string_pretty(&cases)? + "\n"),
        Kind::Inline(seq) => {
            let mut list: Vec<serde_norway::Value> = seq
                .iter()
                .enumerate()
                .filter(|(i, _)| kept(i))
                .map(|(_, c)| c.clone())
                .collect();
            for p in &plan.add {
                let mut m = serde_norway::Mapping::new();
                for (k, v) in p {
                    m.insert(k.as_str().into(), serde_norway::to_value(v)?);
                }
                list.push(serde_norway::Value::Mapping(m));
            }
            let mut top = serde_norway::Mapping::new();
            top.insert("cases".into(), serde_norway::Value::Sequence(list));
            let block = serde_norway::to_string(&top)?;
            (
                home.spec_path.clone(),
                replace_block(&home.spec_text, "cases", &block)?,
            )
        }
    };
    Ok((path, text, cases))
}

/// Replace the top-level block-style `key:` of a YAML document with `block`, leaving every other
/// line as it was. The block runs to the next line that starts a top-level key; blank and comment
/// lines directly above that key belong to it and are kept.
pub(crate) fn replace_block(text: &str, key: &str, block: &str) -> Result<String> {
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let head = format!("{key}:");
    let start = lines
        .iter()
        .position(|l| l.starts_with(&head))
        .ok_or_else(|| {
            anyhow!(
                "the spec has no top-level `{key}:` line to edit; keep the cases in a \
                 `cases_file:` or write `{key}:` at the start of a line"
            )
        })?;
    let top_level = |l: &str| {
        l.chars()
            .next()
            .is_some_and(|c| !c.is_whitespace() && !matches!(c, '#' | '-' | ']' | '}'))
    };
    let mut end = start + 1;
    while end < lines.len() && !top_level(lines[end]) {
        end += 1;
    }
    while end > start + 1 && (lines[end - 1].trim().is_empty() || lines[end - 1].starts_with('#')) {
        end -= 1;
    }
    let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let mut out: String = lines[..start].concat();
    for l in block.lines() {
        out.push_str(l);
        out.push_str(newline);
    }
    out.push_str(&lines[end..].concat());
    Ok(out)
}
