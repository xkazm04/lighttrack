//! The Tools page: each tool's production numbers (the OTLP-ingested `tool_calls`) beside the
//! benchmark's newest tool-use eval run, one row per tool, with the reading the join gives (D67).
//! The join itself lives in core, so `lt mcp report --benchmark` prints the same rows.

use lighttrack_core::time::{Duration, SecondsFormat, Timestamp};
use lighttrack_core::{latest_tool_run, tool_report, BenchmarkRun, ToolReport};
use maud::Html;

use super::data::{Reader, UiResult};
use super::layout::{self, Viewer};
use super::overview::{self, Ctx, Located};
use super::params::Params;
use super::tabs::Page;
use super::{respond, tools_view};

/// How far back the production side reads. `7d` when the URL names none, or one it does not know.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Window {
    Day,
    Week,
    Month,
    All,
}

impl Window {
    pub(crate) const ALL: [Window; 4] = [Window::Day, Window::Week, Window::Month, Window::All];

    pub(crate) fn parse(s: Option<&str>) -> Window {
        match s {
            Some("24h") => Window::Day,
            Some("30d") => Window::Month,
            Some("all") => Window::All,
            _ => Window::Week,
        }
    }

    pub(crate) fn key(self) -> &'static str {
        match self {
            Window::Day => "24h",
            Window::Week => "7d",
            Window::Month => "30d",
            Window::All => "all",
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Window::Day => "last 24 hours",
            Window::Week => "last 7 days",
            Window::Month => "last 30 days",
            Window::All => "all time",
        }
    }

    /// The lower bound, in the fixed-width form the store compares as a string.
    pub(crate) fn since(self, now: Timestamp) -> Option<String> {
        let back = match self {
            Window::Day => Duration::hours(24),
            Window::Week => Duration::days(7),
            Window::Month => Duration::days(30),
            Window::All => return None,
        };
        Some((now - back).to_rfc3339_opts(SecondsFormat::Nanos, true))
    }
}

pub(crate) struct Tools {
    pub(crate) ctx: Ctx,
    pub(crate) window: Window,
    /// The eval run the report read, when the benchmark has one with cases.
    pub(crate) run: Option<BenchmarkRun>,
    pub(crate) report: ToolReport,
    /// False when the backend records no tool calls (it answered 501): the page says so instead of
    /// showing every tool as "not called".
    pub(crate) recorded: bool,
}

async fn load(r: &Reader, ctx: Ctx, p: &Params) -> UiResult<Tools> {
    let window = Window::parse(p.window());
    let since = window.since(Timestamp::now());
    let stats = r.tool_stats(&ctx.project, since.as_deref()).await?;
    let run = latest_tool_run(&ctx.runs).cloned();
    let report = tool_report(stats.as_deref().unwrap_or_default(), run.as_ref());
    Ok(Tools {
        ctx,
        window,
        run,
        report,
        recorded: stats.is_some(),
    })
}

pub(crate) async fn page(r: &Reader, p: &Params) -> UiResult<(String, Html)> {
    let viewer = Viewer::Reader(&r.principal);
    let ctx = match overview::locate(r, &p.pick()).await? {
        Located::Found(c) => *c,
        Located::Empty { index, project } => {
            return Ok(respond::empty_app(
                &index,
                project.as_deref(),
                viewer,
                Page::Tools,
            ))
        }
    };
    let tools = load(r, ctx, p).await?;
    let body = tools_view::render(&tools);
    let title = format!("Tools · {}", tools.ctx.bench.name);
    let chrome = tools.ctx.chrome(Page::Tools, viewer);
    Ok((title, layout::app(&chrome, body)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_defaults_to_a_week_and_round_trips() {
        assert_eq!(Window::parse(None), Window::Week);
        assert_eq!(Window::parse(Some("90d")), Window::Week);
        for w in Window::ALL {
            assert_eq!(Window::parse(Some(w.key())), w);
        }
        assert_eq!(Window::All.since(Timestamp::now()), None);
        let now = Timestamp::now();
        let day = Window::Day.since(now).unwrap_or_default();
        assert!(day.ends_with('Z') && day.len() == "2026-01-01T00:00:00.000000000Z".len());
        assert!(day < now.to_rfc3339_opts(SecondsFormat::Nanos, true));
    }
}
