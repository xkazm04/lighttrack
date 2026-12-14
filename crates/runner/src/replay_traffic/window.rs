//! The window a replay draws from: its bounds, the fetch, and the draw.

use std::collections::BTreeMap;

use anyhow::{bail, Context, Result};
use chrono::{DateTime, Duration, SecondsFormat, Utc};

use lighttrack_core::replay_fold::sha256_hex;
use lighttrack_core::LlmEvent;

use super::select::Replayable;
use crate::cli::Cli;
use crate::dataset_import::enc;
use crate::http::get_paged;

/// Events fetched per page, and the most a window is read to. A window larger than the cap is
/// sampled from its newest `MAX_WINDOW_EVENTS`, and the run says so.
const PAGE: usize = 1000;
const MAX_WINDOW_EVENTS: usize = 20_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Strategy {
    Recent,
    Random,
    Stratified,
}

impl Strategy {
    pub(crate) fn parse(s: &str) -> Result<Strategy> {
        match s {
            "recent" => Ok(Strategy::Recent),
            "random" => Ok(Strategy::Random),
            "stratified" => Ok(Strategy::Stratified),
            other => bail!("--strategy '{other}' is not one of recent | random | stratified"),
        }
    }

    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Strategy::Recent => "recent",
            Strategy::Random => "random",
            Strategy::Stratified => "stratified",
        }
    }
}

/// Draw up to `n` events and return them in **manifest order** (sorted by event id).
///
/// Every strategy is a function of the eligible *set*: `recent` takes the newest, `random` orders
/// by a hash of the id (uniform over ids, and the same draw on every machine — a replay that could
/// not be re-drawn could not be re-run), `stratified` deals round-robin across served targets,
/// newest first within each, so a target that served 2% of the window is not sampled away.
pub(crate) fn sample(
    mut eligible: Vec<Replayable>,
    n: usize,
    strategy: Strategy,
) -> Vec<Replayable> {
    eligible.sort_by(|a, b| a.event_id.cmp(&b.event_id));
    eligible.dedup_by(|a, b| a.event_id == b.event_id);
    let newest_first = |v: &mut Vec<Replayable>| {
        v.sort_by(|a, b| b.ts.cmp(&a.ts).then(a.event_id.cmp(&b.event_id)));
    };
    let mut drawn = match strategy {
        Strategy::Recent => {
            newest_first(&mut eligible);
            eligible.into_iter().take(n).collect::<Vec<_>>()
        }
        Strategy::Random => {
            eligible.sort_by_cached_key(|e| sha256_hex(e.event_id.as_bytes()));
            eligible.into_iter().take(n).collect()
        }
        Strategy::Stratified => {
            let mut by_target: BTreeMap<String, Vec<Replayable>> = BTreeMap::new();
            for e in eligible {
                by_target
                    .entry(e.served_target.clone())
                    .or_default()
                    .push(e);
            }
            let mut queues: Vec<std::vec::IntoIter<Replayable>> = by_target
                .into_values()
                .map(|mut v| {
                    newest_first(&mut v);
                    v.into_iter()
                })
                .collect();
            let mut out = Vec::new();
            while out.len() < n {
                let before = out.len();
                for q in queues.iter_mut() {
                    if out.len() < n {
                        out.extend(q.next());
                    }
                }
                if out.len() == before {
                    break;
                }
            }
            out
        }
    };
    drawn.sort_by(|a, b| a.event_id.cmp(&b.event_id));
    drawn
}

/// `--since` / `--until` as the fixed-width timestamp the events filter compares: `7d`, `36h`,
/// `90m` back from `now`, or an RFC3339 instant as given.
pub(crate) fn resolve_instant(s: &str, now: DateTime<Utc>) -> Result<String> {
    let fixed = |t: DateTime<Utc>| t.to_rfc3339_opts(SecondsFormat::Nanos, true);
    let s = s.trim();
    if let Ok(t) = DateTime::parse_from_rfc3339(s) {
        return Ok(fixed(t.with_timezone(&Utc)));
    }
    let relative = s.char_indices().last().and_then(|(at, unit)| {
        let n: i64 = s[..at].parse().ok().filter(|n| *n > 0)?;
        match unit {
            'd' => Duration::try_days(n),
            'h' => Duration::try_hours(n),
            'm' => Duration::try_minutes(n),
            _ => None,
        }
    });
    match relative {
        Some(back) => Ok(fixed(now - back)),
        None => bail!("'{s}' is not a window bound: use 7d, 36h, 90m or an RFC3339 timestamp"),
    }
}

/// The window's filter, already resolved to what `GET /v1/events` takes.
#[derive(Debug, Clone)]
pub(crate) struct Window {
    pub(crate) project: String,
    pub(crate) since: String,
    pub(crate) until: Option<String>,
    pub(crate) name: Option<String>,
    /// `provider/model` (or a bare model) the served arm is narrowed to.
    pub(crate) served: Option<String>,
}

impl Window {
    fn query(&self) -> String {
        let mut q = format!(
            "/v1/events?project={}&since={}&limit={PAGE}",
            enc(&self.project),
            enc(&self.since)
        );
        if let Some(u) = &self.until {
            q.push_str(&format!("&until={}", enc(u)));
        }
        if let Some(n) = &self.name {
            q.push_str(&format!("&name={}", enc(n)));
        }
        match self.served.as_deref().map(|s| s.split_once('/')) {
            Some(Some((provider, model))) => {
                q.push_str(&format!("&provider={}&model={}", enc(provider), enc(model)));
            }
            Some(None) => q.push_str(&format!(
                "&model={}",
                enc(self.served.as_deref().unwrap_or(""))
            )),
            None => {}
        }
        q
    }
}

/// Read the window, newest first, following the cursor. Inputs come from the events themselves —
/// a dataset built from them has already flattened the system prompt away.
pub(crate) fn fetch_window(
    cli: &Cli,
    http: &reqwest::blocking::Client,
    window: &Window,
) -> Result<Vec<LlmEvent>> {
    let base = window.query();
    let mut out: Vec<LlmEvent> = Vec::new();
    let mut cursor: Option<String> = None;
    loop {
        let path = match &cursor {
            Some(c) => format!("{base}&cursor={}", enc(c)),
            None => base.clone(),
        };
        let (page, next): (Vec<LlmEvent>, _) =
            get_paged(cli, http, &path).context("reading the replay window")?;
        let got = page.len();
        out.extend(page);
        if out.len() >= MAX_WINDOW_EVENTS {
            eprintln!(
                "  note: the window holds more than {MAX_WINDOW_EVENTS} events; the replay draws \
                 from the newest {MAX_WINDOW_EVENTS}. Narrow it with --since / --name."
            );
            out.truncate(MAX_WINDOW_EVENTS);
            break;
        }
        match next {
            Some(c) if got > 0 => cursor = Some(c),
            _ => break,
        }
    }
    Ok(out)
}
