//! Field-level readers for the pack's JSON. The CLI carries no serde derive, so each schema field
//! is read by hand here; `pack` owns the types and the pending / cross-reference rules.

use anyhow::{anyhow, bail, Context, Result};
use serde_json::Value;

use super::pack::{Case, Item, Recording, Row, Target, Verdict};

fn text(v: &Value, key: &str) -> Result<String> {
    v.get(key)
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| anyhow!("missing string `{key}`"))
}

fn opt_text(v: &Value, key: &str) -> Option<String> {
    v.get(key).and_then(Value::as_str).map(str::to_string)
}

/// An item id is a string in the schema, but a hand-edited pack may carry the bare issue number.
fn id_of(v: &Value, key: &str) -> Result<String> {
    match v.get(key) {
        Some(Value::String(s)) => Ok(s.clone()),
        Some(Value::Number(n)) => Ok(n.to_string()),
        _ => bail!("missing `{key}`"),
    }
}

pub(super) fn parse_case(v: &Value) -> Result<Case> {
    let items = v
        .get("items")
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow!("missing `items`"))?
        .iter()
        .enumerate()
        .map(|(i, it)| parse_item(it).with_context(|| format!("items[{i}]")))
        .collect::<Result<Vec<_>>>()?;
    Ok(Case {
        name: text(v, "name")?,
        repo: v
            .pointer("/source/repo")
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow!("missing `source.repo`"))?
            .to_string(),
        input_template: text(v, "input_template")?,
        max_body_chars: v
            .get("max_body_chars")
            .and_then(Value::as_u64)
            .ok_or_else(|| anyhow!("missing `max_body_chars`"))? as usize,
        strip: v
            .get("strip_line_pattern")
            .and_then(Value::as_str)
            .map(regex::Regex::new)
            .transpose()
            .context("`strip_line_pattern` is not a valid regex")?,
        system_prompt: text(v, "system_prompt")?,
        items,
    })
}

fn parse_item(v: &Value) -> Result<Item> {
    let exp = v
        .get("expected")
        .ok_or_else(|| anyhow!("missing `expected`"))?;
    Ok(Item {
        id: id_of(v, "id")?,
        updated_at: text(v, "updated_at")?,
        kind: text(exp, "kind")?,
        sigs: exp
            .get("sigs")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default(),
    })
}

/// `v2`: rows may carry `verdicts` (schema `lighttrack-case-recording/2`); a /1 row is read exactly as
/// before.
pub(super) fn parse_recording(v: &Value, v2: bool) -> Result<Recording> {
    let targets = v
        .get("targets")
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow!("missing `targets`"))?
        .iter()
        .map(|t| {
            Ok(Target {
                id: text(t, "id")?,
                provider: text(t, "provider")?,
                model: text(t, "model")?,
                effort: opt_text(t, "effort"),
            })
        })
        .collect::<Result<Vec<_>>>()?;
    let results = v
        .get("results")
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow!("missing `results`"))?
        .iter()
        .enumerate()
        .map(|(i, r)| parse_row(r, v2).with_context(|| format!("results[{i}]")))
        .collect::<Result<Vec<_>>>()?;
    Ok(Recording {
        recorded_at: text(v, "recorded_at")?,
        version: v
            .pointer("/lighttrack/version")
            .and_then(Value::as_str)
            .unwrap_or("?")
            .to_string(),
        sha: v
            .pointer("/lighttrack/sha")
            .and_then(Value::as_str)
            .unwrap_or("?")
            .to_string(),
        judge: text(v, "judge")?,
        targets,
        results,
    })
}

fn parse_row(v: &Value, v2: bool) -> Result<Row> {
    let verdict = v
        .get("verdict")
        .ok_or_else(|| anyhow!("missing `verdict`"))?;
    let verdicts = match v.get("verdicts").filter(|_| v2) {
        None => Vec::new(),
        Some(m) => m
            .as_object()
            .ok_or_else(|| anyhow!("`verdicts` is not an object"))?
            .iter()
            .map(|(k, x)| {
                parse_verdict(x)
                    .map(|vd| (k.clone(), vd))
                    .with_context(|| format!("verdicts.{k}"))
            })
            .collect::<Result<Vec<_>>>()?,
    };
    Ok(Row {
        item: id_of(v, "item")?,
        target: text(v, "target")?,
        output: text(v, "output")?,
        latency_ms: v.get("latency_ms").and_then(Value::as_u64),
        usage: v.get("usage").filter(|u| u.is_object()).cloned(),
        cost_usd: v.get("cost_usd").and_then(Value::as_f64),
        verdict: parse_verdict(verdict).context("verdict")?,
        verdicts,
    })
}

fn parse_verdict(v: &Value) -> Result<Verdict> {
    let dimensions = v
        .get("dimensions")
        .and_then(Value::as_object)
        .map(|m| {
            m.iter()
                .filter_map(|(k, x)| Some((k.clone(), x.as_f64()?)))
                .collect()
        })
        .unwrap_or_default();
    Ok(Verdict {
        overall: v
            .get("overall")
            .and_then(Value::as_f64)
            .ok_or_else(|| anyhow!("missing `overall`"))?,
        pass: v.get("pass").and_then(Value::as_bool).unwrap_or(false),
        dimensions,
        judge_cost_usd: v.get("judge_cost_usd").and_then(Value::as_f64),
    })
}
