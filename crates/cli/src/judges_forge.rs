//! `lt judges forge`: find out whether another pass threshold would make a judge agree with the
//! labels, on labels the search never saw.
//!
//! Four steps, one verb. With `--rubric` and `--judge` it cuts the labelled pairs in two and
//! tries thresholds on the train half. `--split <id>` shows a split, and with `--thresholds` tries
//! more. `--unseal --trial <id>` reads the sealed half for one candidate, once. `--accept` mints
//! the rubric version a `better` result earned. No judge is called and no calibration is written
//! at any step (`docs/CALIBRATION.md`, "Judge forge").

use std::io::Write;

use anyhow::{bail, Context, Result};
use reqwest::Method;
use serde_json::{json, Value};

use crate::cli::{Cli, ForgeArgs};
use crate::labels_sprint::{Api, Http};
use crate::query::{encode, Query};

mod print;

pub(crate) fn run(cli: &Cli, args: &ForgeArgs) -> Result<()> {
    let mut out = std::io::stdout();
    let answer = forge(&Http(cli), args, &mut out)?;
    if cli.json {
        println!("{}", serde_json::to_string_pretty(&answer)?);
    }
    Ok(())
}

fn with_project(mut body: Value, project: Option<&str>) -> Value {
    if let Some(p) = project {
        body["project_id"] = json!(p);
    }
    body
}

fn read_split(api: &dyn Api, a: &ForgeArgs, id: &str) -> Result<Value> {
    let mut q = Query::new(&format!("/v1/label-splits/{}", encode(id)));
    q.push("project", a.project.as_deref());
    api.send(Method::GET, &q.finish(), None)
}

fn try_thresholds(api: &dyn Api, a: &ForgeArgs, split_id: &str) -> Result<Value> {
    let mut body = with_project(json!({ "split_id": split_id }), a.project.as_deref());
    if !a.thresholds.is_empty() {
        body["thresholds"] = json!(a.thresholds);
    }
    api.send(Method::POST, "/v1/judge-trials", Some(body))
}

/// Run the step the flags ask for, print it, and return the API's answer.
pub(crate) fn forge(api: &dyn Api, a: &ForgeArgs, out: &mut dyn Write) -> Result<Value> {
    let Some(id) = a.split.as_deref() else {
        let mut body = with_project(
            json!({ "rubric_id": a.rubric, "judge": a.judge }),
            a.project.as_deref(),
        );
        if let Some(b) = &a.benchmark {
            body["benchmark_id"] = json!(b);
        }
        let made = api.send(Method::POST, "/v1/label-splits", Some(body))?;
        let split_id = made["split"]["id"]
            .as_str()
            .context("the split has no id")?
            .to_string();
        print::split(out, &made["split"], Some(&made["excluded"]))?;
        let tried = try_thresholds(api, a, &split_id)?;
        print::trials(out, &tried)?;
        return Ok(json!({ "split": made["split"], "trials": tried }));
    };

    if a.unseal {
        let trial = a.trial.as_deref().context("--unseal needs --trial")?;
        // Asked first so a spent split prints what it already found, not only a refusal.
        let now = read_split(api, a, id)?;
        if let Some(stored) = now["split"].get("sealed_result") {
            print::sealed(out, id, stored)?;
            bail!("this split's sealed half was already read; it is read once");
        }
        let path = format!("/v1/label-splits/{}/unseal", encode(id));
        let body = with_project(json!({ "trial_id": trial }), a.project.as_deref());
        let got = api.send(Method::POST, &path, Some(body))?;
        print::sealed(out, id, &got["result"])?;
        return Ok(got);
    }
    if a.accept {
        let path = format!("/v1/label-splits/{}/accept", encode(id));
        let body = with_project(json!({}), a.project.as_deref());
        let got = api.send(Method::POST, &path, Some(body))?;
        let split = read_split(api, a, id)?;
        print::accepted(out, &got, split["split"]["benchmark_id"].as_str())?;
        return Ok(got);
    }
    if !a.thresholds.is_empty() {
        let tried = try_thresholds(api, a, id)?;
        print::trials(out, &tried)?;
        return Ok(tried);
    }
    let got = read_split(api, a, id)?;
    print::split(out, &got["split"], None)?;
    print::ledger(out, &got)?;
    Ok(got)
}

#[cfg(test)]
mod tests;
