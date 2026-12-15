//! `lt judges calibrate --from-labels` — ask the server to measure a judge from stored data (WP7).
//!
//! The `--file` form posts a κ some client computed, which the server stores as `client_claimed`.
//! This form sends no metrics at all: the server pairs the judge's stored verdicts with stored
//! labels (overall, or one `--dimension`), computes the agreement itself and records it as
//! `server_computed`.

use anyhow::{bail, Result};
use reqwest::Method;
use serde_json::{json, Value};

use crate::cli::{Cli, JudgesCmd};
use crate::http::call;

pub(crate) fn from_labels(cli: &Cli, action: &JudgesCmd) -> Result<()> {
    let body = body(action)?;
    call(
        cli,
        Method::POST,
        "/v1/calibrations/compute",
        Some(body),
        "compute_calibration",
    )
}

/// Pure so "an omitted flag sends nothing" is testable — a `null` would read as a deliberate value.
fn body(action: &JudgesCmd) -> Result<Value> {
    let JudgesCmd::Calibrate {
        judge,
        rubric_id,
        dimension,
        kind,
        threshold,
        kappa_bar,
        dry_run,
        project,
        label_source,
        ..
    } = action
    else {
        bail!("not a calibrate command");
    };
    let Some(judge) = judge.as_deref().filter(|j| !j.trim().is_empty()) else {
        bail!("--judge is required with --from-labels");
    };
    let mut b = json!({ "judge": judge });
    for (k, v) in [
        ("project_id", project),
        ("rubric_id", rubric_id),
        ("dimension", dimension),
        ("kind", kind),
        ("label_source", label_source),
    ] {
        if let Some(v) = v.as_deref().filter(|s| !s.is_empty()) {
            b[k] = json!(v);
        }
    }
    for (k, v) in [("threshold", threshold), ("kappa_bar", kappa_bar)] {
        if let Some(v) = v {
            b[k] = json!(v);
        }
    }
    if *dry_run {
        b["dry_run"] = json!(true);
    }
    Ok(b)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::Cli;
    use clap::Parser;

    fn parse(args: &[&str]) -> Result<Value, String> {
        let mut argv = vec!["lt", "judges", "calibrate"];
        argv.extend_from_slice(args);
        let cli = Cli::try_parse_from(argv).map_err(|e| e.to_string())?;
        match cli.cmd {
            crate::cli::Cmd::Judges { action } => body(&action).map_err(|e| e.to_string()),
            _ => Err("not judges".into()),
        }
    }

    #[test]
    fn the_server_side_form_sends_only_what_was_asked() {
        let b = parse(&[
            "--from-labels",
            "--judge",
            "opus",
            "--dimension",
            "containment",
            "--threshold",
            "0.5",
            "--project",
            "p1",
        ])
        .expect("parses");
        assert_eq!(b["judge"], "opus");
        assert_eq!(b["dimension"], "containment");
        assert_eq!(b["threshold"], 0.5);
        assert_eq!(b["project_id"], "p1");
        assert!(
            b.get("rubric_id").is_none() && b.get("dry_run").is_none(),
            "{b}"
        );
        assert!(
            b.get("label_source").is_none(),
            "human is the server's default: {b}"
        );
    }

    /// The compute answer has no table, so a terminal shows it as JSON, warning included.
    #[test]
    fn the_no_model_baseline_warning_reaches_the_terminal() {
        let m = "No better than a rule: the `kind` check alone, with no model, does as well.";
        let answer =
            json!({ "trust": "trusted", "baseline": { "rule": "check:kind", "message": m } });
        let shown = crate::http::present(&answer.to_string(), "compute_calibration", true).unwrap();
        assert!(shown.contains(m), "{shown}");
    }

    /// M32: the judge can be measured against an outcome policy's derived labels instead.
    #[test]
    fn the_label_source_is_sent_when_named_and_only_with_the_server_side_form() {
        let b = parse(&[
            "--from-labels",
            "--judge",
            "opus",
            "--label-source",
            "outcome:github-labels",
        ])
        .expect("parses");
        assert_eq!(b["label_source"], "outcome:github-labels");
        assert!(parse(&["--file", "x.json", "--label-source", "human"]).is_err());
    }

    #[test]
    fn the_two_forms_do_not_mix_and_one_is_required() {
        assert!(parse(&["--from-labels", "--file", "x.json", "--judge", "j"]).is_err());
        assert!(parse(&["--from-labels"]).is_err(), "--judge is required");
        assert!(parse(&[]).is_err(), "--file or --from-labels");
    }
}
