//! Loading a spec file into a [`ResolvedSpec`]: keys checked, `*_file` paths read relative to the
//! spec's own directory, targets mapped onto the API's `BenchTarget`.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use anyhow::{anyhow, bail, Context, Result};
use serde_json::{json, Value};

use lighttrack_core::rubric::{RubricDimension, DEFAULT_RUBRIC_THRESHOLD};
use lighttrack_core::{BenchTarget, BenchmarkCase, Effort, TargetKind};

use super::keys;
use super::{ResolvedSpec, SpecRubric};

/// The project a spec lands in when it names none.
pub(crate) const DEFAULT_PROJECT: &str = "ci";

/// Read and resolve the spec at `path`.
pub(crate) fn load(path: &str) -> Result<ResolvedSpec> {
    let text = std::fs::read_to_string(path).with_context(|| format!("reading spec {path}"))?;
    let dir = Path::new(path)
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_default();
    from_str(&text, &dir).with_context(|| format!("spec {path}"))
}

/// Resolve spec text whose relative paths are taken from `dir`.
pub(crate) fn from_str(text: &str, dir: &Path) -> Result<ResolvedSpec> {
    let doc: Value = serde_norway::from_str(text).context("not valid YAML")?;
    keys::check(&doc, keys::TOP, "the spec")?;
    let name = doc
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .ok_or_else(|| anyhow!("`name` is required (the benchmark's name)"))?
        .to_string();
    let rubric = match (doc.get("rubric"), doc.get("rubric_file")) {
        (Some(r), None) => rubric(r, "rubric")?,
        (None, Some(f)) => {
            let p = rel(dir, f, "rubric_file")?;
            rubric(&read_doc(&p)?, &format!("rubric_file {}", p.display()))?
        }
        (Some(_), Some(_)) => bail!("`rubric` and `rubric_file` are exclusive; give one"),
        (None, None) => bail!("a rubric is required: `rubric:` inline or `rubric_file:`"),
    };
    let targets = match doc.get("targets").and_then(Value::as_array) {
        Some(ts) if !ts.is_empty() => ts
            .iter()
            .enumerate()
            .map(|(i, t)| target(t, dir, &format!("targets[{i}]")))
            .collect::<Result<Vec<_>>>()?,
        _ => bail!("`targets` is required: a non-empty list"),
    };
    let raw_cases = match (doc.get("cases"), doc.get("cases_file")) {
        (Some(c), None) => c
            .as_array()
            .cloned()
            .ok_or_else(|| anyhow!("`cases` must be a list"))?,
        (None, Some(f)) => read_cases_file(&rel(dir, f, "cases_file")?)?,
        (Some(_), Some(_)) => bail!("`cases` and `cases_file` are exclusive; give one"),
        (None, None) => bail!("cases are required: `cases:` inline or `cases_file:`"),
    };
    if raw_cases.is_empty() {
        bail!("the spec has no cases");
    }
    let mut ids = BTreeSet::new();
    let cases = raw_cases
        .iter()
        .enumerate()
        .map(|(i, c)| case(c, &format!("cases[{i}]"), &mut ids))
        .collect::<Result<Vec<_>>>()?;
    let opt_str = |k: &str| -> Result<Option<String>> {
        match doc.get(k) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(s)) => Ok(Some(s.trim().to_string())),
            Some(_) => bail!("`{k}` must be a string"),
        }
    };
    let baseline_score = match doc.get("baseline_score") {
        None | Some(Value::Null) => None,
        Some(v) => Some(
            v.as_f64()
                .ok_or_else(|| anyhow!("`baseline_score` must be a number"))?,
        ),
    };
    Ok(ResolvedSpec {
        name,
        project: opt_str("project")?.unwrap_or_else(|| DEFAULT_PROJECT.to_string()),
        judge: opt_str("judge")?,
        rubric,
        targets,
        cases,
        baseline_score,
        loop_settings: super::tools::loop_settings(&doc)?,
    })
}

/// A rubric object (the `POST /v1/projects/:id/rubrics` body), normalised through core's types so
/// that spelling a default out and leaving it implied describe the same rubric.
fn rubric(v: &Value, at: &str) -> Result<SpecRubric> {
    keys::check_rubric(v, at)?;
    let mut dims = v
        .get("dimensions")
        .and_then(Value::as_array)
        .cloned()
        .ok_or_else(|| anyhow!("{at}: `dimensions` is required"))?;
    // `description` is required by core but says nothing to a mechanical check; the key stands in.
    for d in &mut dims {
        let key = d_key(d);
        if let (Some(key), Some(obj)) = (key, d.as_object_mut()) {
            obj.entry("description").or_insert(json!(key));
        }
    }
    let dimensions: Vec<RubricDimension> =
        serde_json::from_value(Value::Array(dims)).with_context(|| format!("{at}: dimensions"))?;
    let threshold = match v.get("threshold") {
        None => DEFAULT_RUBRIC_THRESHOLD,
        Some(t) => t
            .as_f64()
            .ok_or_else(|| anyhow!("{at}: `threshold` must be a number"))?,
    };
    Ok(SpecRubric {
        name: v.get("name").and_then(Value::as_str).map(str::to_string),
        threshold,
        dimensions,
    })
}

fn d_key(d: &Value) -> Option<String> {
    d.get("key").and_then(Value::as_str).map(str::to_string)
}

fn target(t: &Value, dir: &Path, at: &str) -> Result<BenchTarget> {
    keys::check(t, keys::TARGET, at)?;
    let s = |k: &str| t.get(k).and_then(Value::as_str).map(str::to_string);
    let system_prompt = match (s("system_prompt"), t.get("system_prompt_file")) {
        (Some(p), None) => Some(p),
        (None, Some(f)) => {
            let p = rel(dir, f, &format!("{at}.system_prompt_file"))?;
            Some(std::fs::read_to_string(&p).with_context(|| format!("reading {}", p.display()))?)
        }
        (Some(_), Some(_)) => bail!("{at}: `system_prompt` and `system_prompt_file` are exclusive"),
        (None, None) => None,
    };
    let effort: Option<Effort> = match t.get("effort") {
        None | Some(Value::Null) => None,
        Some(e) => Some(
            serde_json::from_value(e.clone())
                .with_context(|| format!("{at}: `effort` (low|medium|high|xhigh|max)"))?,
        ),
    };
    let schema = match t.get("schema_file") {
        None => None,
        Some(f) => Some(read_doc(&rel(dir, f, &format!("{at}.schema_file"))?)?),
    };
    let label = s("label").filter(|l| !l.trim().is_empty());
    let tools = super::tools::tools_file(t, dir, at, s("provider").as_deref())?;
    let (provider, model, kind, label) = match s("http") {
        Some(url) => {
            for k in ["provider", "model", "effort", "schema_file"] {
                if t.get(k).is_some() {
                    bail!("{at}: `{k}` has no meaning on an `http` target, whose endpoint owns its own answer");
                }
            }
            // An endpoint has no provider/model of its own: the label names it, else the url.
            let label = label.unwrap_or_else(|| url.clone());
            (
                "http".to_string(),
                label.clone(),
                TargetKind::Http { url },
                Some(label),
            )
        }
        None => {
            let need = |k: &str| {
                s(k).filter(|v| !v.trim().is_empty())
                    .ok_or_else(|| anyhow!("{at}: `{k}` is required (or `http:` for an endpoint)"))
            };
            (need("provider")?, need("model")?, TargetKind::Model, label)
        }
    };
    Ok(BenchTarget {
        provider,
        model,
        system_prompt,
        label,
        prompt_ref: None,
        effort,
        kind,
        limits: None,
        schema,
        tools,
    })
}

fn case(c: &Value, at: &str, ids: &mut BTreeSet<String>) -> Result<BenchmarkCase> {
    keys::check(c, keys::CASE, at)?;
    let text = |k: &str| -> Result<Option<String>> {
        Ok(match c.get(k) {
            None | Some(Value::Null) => None,
            Some(Value::String(s)) => Some(s.clone()),
            // YAML reads `expected: 4` as a number; the case means the text "4".
            Some(v @ (Value::Number(_) | Value::Bool(_))) => Some(v.to_string()),
            Some(_) => bail!("{at}: `{k}` must be text"),
        })
    };
    Ok(BenchmarkCase {
        id: super::tools::case_id(c, at, ids)?,
        holdout: super::tools::holdout(c, at)?,
        input: text("input")?.ok_or_else(|| anyhow!("{at}: `input` is required"))?,
        expected: super::tools::expected(c, at)?,
        output: None,
        difficulty: None,
    })
}

/// A `*_file` value resolved against the spec's directory (an absolute path is kept as given).
pub(super) fn rel(dir: &Path, v: &Value, key: &str) -> Result<PathBuf> {
    let f = v
        .as_str()
        .filter(|f| !f.trim().is_empty())
        .ok_or_else(|| anyhow!("`{key}` must be a file path"))?;
    Ok(dir.join(f))
}

/// A JSON or YAML document, by extension (`.json` is read strictly as JSON).
pub(super) fn read_doc(p: &Path) -> Result<Value> {
    let text = std::fs::read_to_string(p).with_context(|| format!("reading {}", p.display()))?;
    let is_json = p
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("json"));
    if is_json {
        serde_json::from_str(&text).with_context(|| format!("{} is not valid JSON", p.display()))
    } else {
        serde_norway::from_str(&text).with_context(|| format!("{} is not valid YAML", p.display()))
    }
}

/// A cases file: a JSON array, or JSONL (one case per non-blank line).
fn read_cases_file(p: &Path) -> Result<Vec<Value>> {
    let text = std::fs::read_to_string(p).with_context(|| format!("reading {}", p.display()))?;
    if text.trim_start().starts_with('[') {
        return serde_json::from_str(&text)
            .with_context(|| format!("{} is not a JSON array", p.display()));
    }
    text.lines()
        .enumerate()
        .filter(|(_, l)| !l.trim().is_empty())
        .map(|(i, l)| {
            serde_json::from_str(l).with_context(|| format!("{} line {}", p.display(), i + 1))
        })
        .collect()
}
