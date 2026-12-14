//! Telling the operator what a finished replay found: the Markdown view on stdout, what went
//! unmeasured on stderr, and the report files when asked for.
//!
//! The view printed here is rendered from the same body `GET /v1/replays/{id}` answers with, so
//! what scrolls past in a terminal and what an agent reads back later are one document.

use anyhow::{Context, Result};

use super::report::{self, Built};
use super::score::CaseScores;
use crate::budget::Budget;

pub(crate) struct Emit<'a> {
    pub(crate) built: &'a Built,
    pub(crate) replay_id: &'a str,
    pub(crate) name: &'a str,
    pub(crate) scores: &'a [CaseScores],
    pub(crate) budget: &'a Budget,
    /// Verdicts `POST /v1/scores` refused.
    pub(crate) unrecorded: u32,
    pub(crate) report: Option<&'a str>,
    pub(crate) report_md: Option<&'a str>,
}

pub(crate) fn emit(e: &Emit<'_>) -> Result<()> {
    let body = report::as_api_body(e.built, e.replay_id, e.name);
    let md = lighttrack_render::render("get_replay", &body)
        .unwrap_or_else(|| serde_json::to_string_pretty(&body).unwrap_or_default());
    println!("\n{md}");
    let errors: Vec<&String> = e.scores.iter().flat_map(|s| &s.errors).collect();
    if !errors.is_empty() {
        eprintln!("{} arm(s) got no verdict (counted as void):", errors.len());
        for err in errors.iter().take(5) {
            eprintln!("  ! {err}");
        }
    }
    if e.budget.halted() {
        eprintln!(
            "the cost ceiling (${:.2}) stopped the candidate arm after ${:.4}: the replay is \
             partial",
            e.budget.limit_usd().unwrap_or_default(),
            e.budget.spent_usd()
        );
    }
    if e.unrecorded > 0 {
        eprintln!(
            "{} verdict(s) were not recorded; the run report still carries them.",
            e.unrecorded
        );
    }
    if let Some(path) = e.report {
        std::fs::write(path, serde_json::to_string_pretty(&body)?)
            .with_context(|| format!("writing --report {path}"))?;
    }
    if let Some(path) = e.report_md {
        std::fs::write(path, &md).with_context(|| format!("writing --report-md {path}"))?;
    }
    Ok(())
}
