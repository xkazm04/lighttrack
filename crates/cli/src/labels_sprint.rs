//! `lt labels sprint`: label a benchmark's stored answers in the terminal.
//!
//! Line mode on stdin and stdout, so it works over SSH and from a piped answer file, with no
//! terminal library. The server owns everything that could bend the result: which cells are
//! asked, in what order, and when the evidence is enough (`docs/CALIBRATION.md`, "Label sprint").
//! This loop only shows one item, reads one key, and posts one label.

use std::io::{BufRead, Write};

use anyhow::{bail, Context, Result};
use reqwest::Method;
use serde_json::{json, Value};

use crate::cli::{Cli, SprintArgs};
use crate::query::{encode, Query};

mod print;

/// The API as the loop needs it: one JSON request, one JSON answer, an error for any refusal.
pub(crate) trait Api {
    fn send(&self, method: Method, path: &str, body: Option<Value>) -> Result<Value>;
}

pub(crate) struct Http<'a>(pub(crate) &'a Cli);

impl Api for Http<'_> {
    fn send(&self, method: Method, path: &str, body: Option<Value>) -> Result<Value> {
        let cli = self.0;
        let mut req =
            crate::http::client().request(method.clone(), crate::http::url(&cli.base, path));
        if let Some(k) = &cli.key {
            req = req.bearer_auth(k);
        }
        if let Some(b) = body {
            req = req.json(&b);
        }
        let resp = req
            .send()
            .with_context(|| format!("{method} {path}: could not reach {}", cli.base))?;
        let status = resp.status();
        let text = resp.text()?;
        if !status.is_success() {
            let why = crate::http::error_line(&text).unwrap_or(text);
            bail!("{method} {path}: HTTP {} {why}", status.as_u16());
        }
        serde_json::from_str(&text).with_context(|| format!("{method} {path}: not JSON"))
    }
}

pub(crate) fn run(cli: &Cli, args: &SprintArgs) -> Result<()> {
    let stdin = std::io::stdin();
    let mut out = std::io::stdout();
    let result = sprint(&Http(cli), args, &mut stdin.lock(), &mut out)?;
    if cli.json {
        if let Some(r) = result {
            println!("{}", serde_json::to_string_pretty(&r)?);
        }
    }
    Ok(())
}

/// Open or resume the session.
fn session(api: &dyn Api, a: &SprintArgs) -> Result<Value> {
    if let Some(id) = &a.resume {
        let mut q = Query::new(&format!("/v1/label-sessions/{}", encode(id)));
        q.push("project", a.project.as_deref());
        let got = api.send(Method::GET, &q.finish(), None)?;
        return Ok(got["session"].clone());
    }
    let mut body = json!({ "benchmark_id": a.benchmark, "labeler": a.labeler });
    for (k, v) in [
        ("project_id", a.project.as_ref().map(|v| json!(v))),
        ("matrix", a.matrix.as_ref().map(|v| json!(v))),
        ("budget", a.budget.map(|v| json!(v))),
        ("dimension", a.dimension.as_ref().map(|v| json!(v))),
        ("threshold", a.threshold.map(|v| json!(v))),
        ("blind", a.show_judge.then_some(json!(false))),
    ] {
        if let Some(v) = v {
            body[k] = v;
        }
    }
    api.send(Method::POST, "/v1/label-sessions", Some(body))
}

/// What one line of input asks for.
#[derive(Debug, PartialEq)]
enum Key {
    Answer(bool),
    Note,
    Skip,
    Quit,
    Unknown,
}

fn key(line: &str) -> Key {
    match line.trim().to_ascii_lowercase().as_str() {
        "p" | "pass" => Key::Answer(true),
        "f" | "fail" => Key::Answer(false),
        "n" | "note" => Key::Note,
        "s" | "skip" => Key::Skip,
        "q" | "quit" => Key::Quit,
        _ => Key::Unknown,
    }
}

/// One line of input without its line ending; `None` at end of input.
fn read(input: &mut dyn BufRead) -> Result<Option<String>> {
    let mut line = String::new();
    if input.read_line(&mut line)? == 0 {
        return Ok(None);
    }
    Ok(Some(line.trim_end_matches(['\r', '\n']).to_string()))
}

/// Run the session to its end, or until the labeler quits. Returns the `finish` result, or `None`
/// when the session was left open.
pub(crate) fn sprint(
    api: &dyn Api,
    a: &SprintArgs,
    input: &mut dyn BufRead,
    out: &mut dyn Write,
) -> Result<Option<Value>> {
    let s = session(api, a)?;
    let id = s["id"]
        .as_str()
        .context("the session has no id")?
        .to_string();
    let labeler = a
        .labeler
        .clone()
        .or_else(|| s["labeler"].as_str().map(str::to_string))
        .context("--labeler is required")?;
    print::header(out, &s)?;
    if s["status"] != "open" {
        return finish(api, a, &id, out).map(Some);
    }

    let mut after = 0u64;
    'items: loop {
        let mut q = Query::new(&format!("/v1/label-sessions/{}/next", encode(&id)));
        q.push("project", a.project.as_deref());
        q.push_raw("after", (after > 0).then_some(after));
        let next = api.send(Method::GET, &q.finish(), None)?;
        if next["stop"] == "futile" {
            writeln!(
                out,
                "\nStopped early: agreement on every remaining item could not bring kappa to \
                 the bar. {} labels saved.",
                next["labels_saved"].as_u64().unwrap_or(0)
            )?;
        }
        let item = &next["item"];
        if item.is_null() {
            break;
        }
        print::item(out, item)?;
        let mut note: Option<String> = None;
        loop {
            write!(out, "  p pass, f fail, n note, s skip, q quit > ")?;
            out.flush()?;
            // End of input is a quit: a piped answer file that runs out leaves the session open.
            let line = read(input)?;
            match line.as_deref().map(key).unwrap_or(Key::Quit) {
                Key::Answer(pass) => {
                    let mut body = json!({
                        "subject": item["subject"], "value": if pass { 1.0 } else { 0.0 },
                        "pass": pass, "labeler": labeler, "session_id": id,
                    });
                    if let Some(p) = &a.project {
                        body["project_id"] = json!(p);
                    }
                    if let Some(n) = note.take() {
                        body["note"] = json!(n);
                    }
                    api.send(Method::POST, "/v1/labels", Some(body))?;
                    after = item["position"].as_u64().unwrap_or(0);
                    continue 'items;
                }
                Key::Note => {
                    write!(out, "  note > ")?;
                    out.flush()?;
                    note = read(input)?.filter(|n| !n.trim().is_empty());
                }
                Key::Skip => {
                    after = item["position"].as_u64().unwrap_or(0);
                    continue 'items;
                }
                Key::Quit => {
                    writeln!(
                        out,
                        "\nLeft open at {} of {} answered. Nothing is recorded until the queue \
                         is finished.\nResume with: lt labels sprint --resume {id}",
                        next["answered"], next["total"]
                    )?;
                    return Ok(None);
                }
                Key::Unknown => writeln!(out, "  (one of p, f, n, s, q)")?,
            }
        }
    }
    finish(api, a, &id, out).map(Some)
}

fn finish(api: &dyn Api, a: &SprintArgs, id: &str, out: &mut dyn Write) -> Result<Value> {
    let body = match &a.project {
        Some(p) => json!({ "project_id": p }),
        None => json!({}),
    };
    let path = format!("/v1/label-sessions/{}/finish", encode(id));
    let result = api.send(Method::POST, &path, Some(body))?;
    print::result(out, id, &result)?;
    Ok(result)
}

#[cfg(test)]
#[path = "labels_sprint/tests.rs"]
mod tests;
