//! `judge-forge`: try another judge model on a label split's train half.
//!
//! The runner is the half of Judge Forge that can call a judge. It reads the split's train-half
//! items from the API (each case and the stored answer, and nothing of the labels or the stock
//! judge), re-judges every answer with the candidate judge under the split's rubric, and posts
//! one verdict per item. The API holds the labels and computes κ; this command prints what it
//! answers. The judge is called directly and is unbudgeted, like every judge call in this repo:
//! never through `lt-gateway`.
//!
//! All or nothing: if any item cannot be judged, no trial is posted, because a trial over part of
//! the half is not comparable with the stock judge on the whole of it.

use anyhow::{bail, Context, Result};
use serde::Deserialize;
use serde_json::{json, Value};

use lighttrack_core::{Benchmark, BenchmarkCase, Rubric};
use lighttrack_engine::{parse_judge_spec, EngineConfig};

use crate::bench::{fetch_prices, judge_output};
use crate::cli::Cli;
use crate::http::{get, post};
use crate::util::parallel_map;

pub(crate) struct ForgeArgs<'a> {
    pub(crate) split: &'a str,
    /// The candidate judge, `[provider/]model[@effort]`.
    pub(crate) judge: &'a str,
    pub(crate) project: Option<&'a str>,
    pub(crate) samples: u32,
}

#[derive(Deserialize)]
struct Item {
    score_id: String,
    input: String,
    #[serde(default)]
    expected: Option<String>,
    candidate: String,
}

#[derive(Deserialize)]
struct Items {
    rubric_id: String,
    items: Vec<Item>,
    #[serde(default)]
    unservable: Value,
}

/// `kappa 0.512 (95% 0.21 to 0.80)`, or why there is none.
fn kappa(v: &Value) -> String {
    match v["kappa"].as_f64() {
        None => "kappa undefined (one class on a side)".to_string(),
        Some(k) => match (v["kappa_lo"].as_f64(), v["kappa_hi"].as_f64()) {
            (Some(lo), Some(hi)) => format!("kappa {k:.3} (95% {lo:.2} to {hi:.2})"),
            _ => format!("kappa {k:.3}"),
        },
    }
}

/// What the API answered, as the lines an operator reads.
pub(crate) fn summary(resp: &Value, stock_judge: &str, candidate: &str) -> String {
    let stock = &resp["stock_on_same"];
    let mut out = format!(
        "train half, pass line {:.2}:\n  stock     {stock_judge}: {}\n",
        resp["rubric_threshold"].as_f64().unwrap_or(0.0),
        kappa(stock),
    );
    match resp["trials"].get(0) {
        Some(t) => {
            let delta = match (t["kappa"].as_f64(), stock["kappa"].as_f64()) {
                (Some(a), Some(b)) => format!("  ({:+.3} vs stock)", a - b),
                _ => String::new(),
            };
            out.push_str(&format!(
                "  candidate {candidate}: {}{delta}\n  on {} item(s), the same for both. trial {}\n",
                kappa(t),
                t["n"].as_u64().unwrap_or(0),
                t["id"].as_str().unwrap_or("?"),
            ));
        }
        None => out.push_str(&format!(
            "  candidate {candidate}: no kappa, it put every item on one side. Nothing was stored.\n"
        )),
    }
    out.push_str(
        "This is the train half. One judge tried once is a fair reading; the best of several \
         flatters itself.\nA judge model is never read on the sealed half and nothing here \
         certifies it. To earn trust: set it as the benchmark's judge, rerun, then `lt labels \
         sprint`.\n",
    );
    out
}

pub(crate) fn run(
    cli: &Cli,
    http: &reqwest::blocking::Client,
    engine: &EngineConfig,
    a: &ForgeArgs,
) -> Result<()> {
    let q = a.project.map_or(String::new(), |p| format!("?project={p}"));
    let split: Value = get(cli, http, &format!("/v1/label-splits/{}{q}", a.split))
        .context("reading the label split")?;
    let stock_judge = split["split"]["judge"].as_str().unwrap_or("?").to_string();
    let Items {
        rubric_id,
        items,
        unservable,
    } = get(cli, http, &format!("/v1/label-splits/{}/items{q}", a.split))
        .context("reading the split's train-half items")?;
    if items.is_empty() {
        bail!(
            "the split has no train-half item a judge can be asked about again (unservable: \
             {unservable}): its verdicts kept no complete answer or their cases are gone"
        );
    }
    let rubric: Rubric = get(cli, http, &format!("/v1/rubrics/{rubric_id}"))
        .context("reading the split's rubric")?;
    let (jp, jm) = parse_judge_spec(a.judge);
    let prices = fetch_prices(cli, http);
    println!(
        "judge-forge: re-judging {} train-half answer(s) of split {} with {jp}/{jm} (stock judge: \
         {stock_judge})",
        items.len(),
        a.split
    );

    // The rubric arm of `judge_output` reads nothing of the benchmark; a stored rubric is always
    // present here, because a split is made of one rubric's verdicts.
    let bench: Benchmark = serde_json::from_value(json!({
        "id": "", "project_id": "", "name": "judge-forge", "rubric": "", "judge_model": a.judge,
    }))
    .context("building the judging context")?;
    let line = rubric.threshold;
    let rubric = Some(rubric);
    let results = parallel_map(items.len(), cli.jobs, |i| {
        let it = &items[i];
        let case = BenchmarkCase {
            id: None,
            holdout: false,
            input: it.input.clone(),
            expected: it.expected.clone(),
            output: None,
            difficulty: None,
            source_event_id: None,
            tier: None,
            git_ref: None,
            env: None,
        };
        judge_output(
            engine,
            &jp,
            &jm,
            &rubric,
            &bench,
            &case,
            &it.candidate,
            a.samples.max(1),
            &prices,
        )
    });
    let failed = results.iter().filter(|r| r.is_err()).count();
    if let Some(Err(first)) = results.iter().find(|r| r.is_err()) {
        bail!(
            "{failed} of {} item(s) could not be judged (first: {first:#}). No trial was posted",
            items.len()
        );
    }
    let judged: Vec<_> = results.into_iter().filter_map(Result::ok).collect();
    let cost: f64 = judged.iter().map(|j| j.cost).sum();
    let verdicts: Vec<Value> = items
        .iter()
        .zip(&judged)
        .map(|(it, j)| json!({ "score_id": it.score_id, "value": j.overall.clamp(0.0, 1.0) }))
        .collect();
    let mut body = json!({
        "split_id": a.split, "judge": a.judge, "verdicts": verdicts, "cost_usd": cost,
    });
    if let Some(p) = a.project {
        body["project_id"] = json!(p);
    }
    let resp = post(cli, http, "/v1/judge-trials", &body).context("posting the trial")?;
    print!("{}", summary(&resp, &stock_judge, &format!("{jp}/{jm}")));
    // Which side the candidate fell on, by the same reading the server makes of its values: the
    // first thing to look at when it agrees with nobody, or with everybody.
    let passed = judged.iter().filter(|j| j.overall >= line).count();
    println!(
        "candidate verdicts: {passed} pass, {} fail at the pass line. judge calls: {} at ${cost:.4}",
        judged.len() - passed,
        judged.len()
    );
    Ok(())
}

#[cfg(test)]
#[path = "judge_forge_tests.rs"]
mod tests;
