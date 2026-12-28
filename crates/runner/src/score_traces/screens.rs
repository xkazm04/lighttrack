//! `/v1/trace-screens`: reading back what was already screened, and storing what was looked at.
//!
//! A screen is stored through its own route and never as a score. A trace with any score at all no
//! longer counts as unscored, and the score-drop alert would average numbers no judge produced.

use std::fmt;

use anyhow::{bail, Result};
use lighttrack_core::TraceScreen;
use serde::Deserialize;
use serde_json::json;

use crate::calibration_post::urlencode;
use crate::cli::Cli;
use crate::http::{get, post};

const PATH: &str = "/v1/trace-screens";
/// Screens per request. Each is a few hundred bytes, well under any body limit.
const CHUNK: usize = 200;

#[derive(Deserialize)]
struct Page {
    screens: Vec<TraceScreen>,
}

/// The API has no such route, or its store cannot hold screens. Asking again changes nothing, so
/// this ends the run, daemon included.
#[derive(Debug)]
pub(super) struct ScreensUnavailable(String);

impl fmt::Display for ScreensUnavailable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "this API cannot store trace screens ({}). --screen and --evidence trace need a server \
             with {PATH} (upgrade lt-api) on a store that implements it (SQLite or Postgres). \
             Nothing was judged.",
            self.0
        )
    }
}

impl std::error::Error for ScreensUnavailable {}

fn checked<T>(r: Result<T>) -> Result<T> {
    r.map_err(|e| {
        let said = e.to_string();
        let permanent = ["-> HTTP 404", "-> HTTP 405", "-> HTTP 501"]
            .iter()
            .any(|s| said.contains(s));
        if permanent {
            ScreensUnavailable(said).into()
        } else {
            e
        }
    })
}

/// Ask once before anything is paid for. Whole-trace evidence asks too, screened or not: a server
/// without this route would record the verdict as one over the root exchange, and the next cycle
/// would not recognise it and pay again.
pub(super) fn check(cli: &Cli, http: &reqwest::blocking::Client, project: &str) -> Result<()> {
    let path = format!("{PATH}?project={}&limit=1", urlencode(project));
    checked(get::<serde_json::Value>(cli, http, &path)).map(|_| ())
}

/// The newest screen of `trace_id` by `screener` over exactly this evidence.
pub(super) fn stored(
    cli: &Cli,
    http: &reqwest::blocking::Client,
    project: &str,
    screener: &str,
    trace_id: &str,
    digest: &str,
) -> Result<Option<TraceScreen>> {
    let path = format!(
        "{PATH}?project={}&screener={}&trace_id={}",
        urlencode(project),
        urlencode(screener),
        urlencode(trace_id)
    );
    let found = checked(get::<Page>(cli, http, &path))?.screens;
    // A server that does not know a filter ignores it. Its page would then rarely hold this trace,
    // and every cycle would pay to screen again what is already stored.
    if let Some(other) = found.iter().find(|s| s.trace_id != trace_id) {
        bail!(
            "asked {PATH} for trace {trace_id} and got one for {}: this API does not filter by \
             trace_id, so nothing already screened can be recognised",
            other.trace_id
        );
    }
    Ok(found
        .into_iter()
        .filter(|s| s.screener == screener && s.evidence_digest == digest)
        .max_by_key(|s| s.created_at))
}

pub(super) fn store(
    cli: &Cli,
    http: &reqwest::blocking::Client,
    screens: &[TraceScreen],
) -> Result<()> {
    for some in screens.chunks(CHUNK) {
        checked(post(cli, http, PATH, &json!(some)))?;
    }
    Ok(())
}
