//! Landing a spec in the API: the project if it is missing, then the benchmark — reused only when
//! its stored definition is the spec's exactly, because run history pairs within one benchmark and
//! a benchmark whose cases or rubric moved under the same name would pair two different tests.

use anyhow::{Context, Result};
use serde_json::{json, Value};

use lighttrack_core::{Benchmark, Rubric};

use super::ResolvedSpec;
use crate::cli::Cli;
use crate::http::{get, post};

/// Where the spec landed.
#[derive(Debug, Clone)]
pub(crate) struct Upserted {
    pub(crate) benchmark: Benchmark,
    pub(crate) project: String,
}

/// Upsert `spec` into `project` (or the spec's own), judged by `judge`.
pub(crate) fn upsert(
    cli: &Cli,
    http: &reqwest::blocking::Client,
    spec: &ResolvedSpec,
    project: Option<&str>,
    judge: &str,
) -> Result<Upserted> {
    let pid = project.unwrap_or(&spec.project).to_string();
    ensure_project(cli, http, &pid)?;
    let mut same_name: Vec<Benchmark> =
        get::<Vec<Benchmark>>(cli, http, &format!("/v1/projects/{pid}/benchmarks"))
            .context("listing the project's benchmarks")?
            .into_iter()
            .filter(|b| b.name == spec.name)
            .collect();
    same_name.sort_by_key(|b| std::cmp::Reverse(b.created_at));
    for b in &same_name {
        let rubric: Option<Rubric> = match &b.rubric_id {
            Some(r) => get(cli, http, &format!("/v1/rubrics/{r}")).ok(),
            None => None,
        };
        if definition_matches(b, rubric.as_ref(), spec, judge) {
            println!("spec: reusing benchmark '{}' ({})", spec.name, b.id);
            return Ok(Upserted {
                benchmark: b.clone(),
                project: pid,
            });
        }
    }
    let benchmark = create(cli, http, &pid, spec, judge)?;
    if same_name.is_empty() {
        println!("spec: created benchmark '{}' ({})", spec.name, benchmark.id);
    } else {
        println!(
            "benchmark '{}' definition changed: created {} (history does not pair across definitions)",
            spec.name, benchmark.id
        );
    }
    Ok(Upserted {
        benchmark,
        project: pid,
    })
}

/// Create the project when it does not exist. A 409 from a racing creator is the same outcome.
fn ensure_project(cli: &Cli, http: &reqwest::blocking::Client, pid: &str) -> Result<()> {
    let known: Vec<Value> = get(cli, http, "/v1/projects").unwrap_or_default();
    if known.iter().any(|p| p["id"].as_str() == Some(pid)) {
        return Ok(());
    }
    match post(
        cli,
        http,
        "/v1/projects",
        &json!({ "id": pid, "name": pid }),
    ) {
        Ok(_) => {
            println!("spec: created project '{pid}'");
            Ok(())
        }
        Err(e) if e.to_string().contains("HTTP 409") => Ok(()),
        Err(e) => Err(e).with_context(|| format!("creating project '{pid}'")),
    }
}

fn create(
    cli: &Cli,
    http: &reqwest::blocking::Client,
    pid: &str,
    spec: &ResolvedSpec,
    judge: &str,
) -> Result<Benchmark> {
    let rubric_body = json!({
        "name": spec.rubric.name.clone().unwrap_or_else(|| spec.name.clone()),
        "threshold": spec.rubric.threshold,
        "dimensions": spec.rubric.dimensions,
    });
    let rubric: Rubric = serde_json::from_value(
        post(
            cli,
            http,
            &format!("/v1/projects/{pid}/rubrics"),
            &rubric_body,
        )
        .context("creating the spec's rubric")?,
    )
    .context("decoding the created rubric")?;
    let mut body = json!({
        "name": spec.name,
        "rubric": "",
        "judge_model": judge,
        "targets": spec.targets,
        "dataset": spec.cases,
        "rubric_id": rubric.id,
    });
    if let Some(b) = spec.baseline_score {
        body["baseline_score"] = json!(b);
    }
    let created = post(cli, http, &format!("/v1/projects/{pid}/benchmarks"), &body)
        .context("creating the spec's benchmark")?;
    serde_json::from_value(created).context("decoding the created benchmark")
}

/// Whether a stored benchmark is this spec's definition: targets, cases, rubric content, judge
/// (only when a dimension is model-judged) and `baseline_score`. Compared as the API's own types
/// re-serialised, so a default spelled out and a default left implied are the same definition.
pub(crate) fn definition_matches(
    b: &Benchmark,
    rubric: Option<&Rubric>,
    spec: &ResolvedSpec,
    judge: &str,
) -> bool {
    let Ok(targets) = crate::bench::parse_targets(&b.target) else {
        return false;
    };
    let same_rubric = rubric.is_some_and(|r| {
        r.threshold == spec.rubric.threshold && json!(r.dimensions) == json!(spec.rubric.dimensions)
    });
    let judge_ok = !spec.model_judged() || b.judge_model == judge;
    b.dataset_ref.is_none()
        && same_rubric
        && judge_ok
        && b.baseline_score == spec.baseline_score
        && json!(targets) == json!(spec.targets)
        && json!(b.dataset) == json!(spec.cases)
}
