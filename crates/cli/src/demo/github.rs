//! Issue text, fetched by id at run time. The pack stores ids and `updated_at` only (issue text
//! belongs to its authors), so an issue edited since the recording no longer matches what the
//! targets were shown: it is skipped and counted, never seeded against the wrong text.

use std::collections::HashMap;
use std::io::{IsTerminal, Write};

use anyhow::{Context, Result};
use serde_json::Value;

use super::pack::Item;

const GITHUB_API: &str = "https://api.github.com";
const TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

pub(crate) struct IssueText {
    pub(crate) title: String,
    pub(crate) body: String,
}

/// What one request answered, before it is judged against the pack.
pub(crate) enum Fetched {
    Issue {
        title: String,
        body: String,
        updated_at: String,
    },
    /// Any non-200 that is not a rate limit: a 404 (deleted), a 410, a 301 (transferred).
    Missing,
    RateLimited,
}

#[derive(Default)]
pub(crate) struct FetchReport {
    pub(crate) texts: HashMap<String, IssueText>,
    /// Edited since the recording: `updated_at` no longer matches.
    pub(crate) changed: usize,
    /// Gone or unreadable (404 and friends).
    pub(crate) missing: usize,
    /// Set when GitHub refused for rate: how many items had been fetched by then.
    pub(crate) rate_limited_after: Option<usize>,
    /// The items never fetched because of it, in pack order.
    pub(crate) unfetched: Vec<String>,
    pub(crate) total: usize,
}

impl IssueText {
    /// Stands in for text GitHub's rate limit withheld. The recorded answers, verdicts and labels do
    /// not need the text, so the issue keeps them and shows where to read it: dropping it instead
    /// would give a user without a token a different kappa from the published one.
    pub(crate) fn link(repo: &str, id: &str) -> Self {
        IssueText {
            title: format!("{repo}#{id}"),
            body: format!(
                "(issue text not fetched: GitHub's rate limit; read it at \
                 https://github.com/{repo}/issues/{id})"
            ),
        }
    }
}

/// Fetch every item's text through `fetch`, skipping and counting what no longer matches, and
/// stopping at the first rate-limit refusal — every request after it would be refused too.
pub(crate) fn fetch_all(
    items: &[Item],
    mut fetch: impl FnMut(&Item) -> Result<Fetched>,
    mut progress: impl FnMut(usize, usize),
) -> Result<FetchReport> {
    let mut rep = FetchReport {
        total: items.len(),
        ..Default::default()
    };
    for (i, item) in items.iter().enumerate() {
        progress(i + 1, items.len());
        match fetch(item)? {
            Fetched::Issue {
                title,
                body,
                updated_at,
            } => {
                if updated_at.trim() == item.updated_at.trim() {
                    rep.texts.insert(item.id.clone(), IssueText { title, body });
                } else {
                    rep.changed += 1;
                }
            }
            Fetched::Missing => rep.missing += 1,
            Fetched::RateLimited => {
                rep.rate_limited_after = Some(rep.texts.len());
                rep.unfetched = items[i..].iter().map(|it| it.id.clone()).collect();
                break;
            }
        }
    }
    Ok(rep)
}

pub(crate) fn client() -> Result<reqwest::blocking::Client> {
    reqwest::blocking::Client::builder()
        .timeout(TIMEOUT)
        .user_agent("lighttrack-demo")
        .build()
        .context("building the GitHub client")
}

/// One `GET /repos/<repo>/issues/<n>`.
pub(crate) fn fetch_one(
    http: &reqwest::blocking::Client,
    repo: &str,
    id: &str,
    token: Option<&str>,
) -> Result<Fetched> {
    let mut req = http
        .get(format!("{GITHUB_API}/repos/{repo}/issues/{id}"))
        .header("Accept", "application/vnd.github+json");
    if let Some(t) = token.filter(|t| !t.trim().is_empty()) {
        req = req.bearer_auth(t.trim());
    }
    let resp = req
        .send()
        .with_context(|| format!("could not reach {GITHUB_API} (fetching issue {id})"))?;
    let status = resp.status().as_u16();
    if is_rate_limit(status) {
        return Ok(Fetched::RateLimited);
    }
    if status != 200 {
        return Ok(Fetched::Missing);
    }
    let v: Value = resp
        .json()
        .with_context(|| format!("issue {id}: GitHub answered 200 with a body that is not JSON"))?;
    let s = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    Ok(Fetched::Issue {
        title: s("title"),
        body: s("body"),
        updated_at: s("updated_at"),
    })
}

/// GitHub answers both its primary (60/hour unauthenticated) and secondary limits with 403 or 429.
fn is_rate_limit(status: u16) -> bool {
    matches!(status, 403 | 429)
}

/// The `fetching issues 12/36` line, redrawn in place on an interactive stderr (stdout stays the
/// report). Captured stderr gets the final count only, not a `\r`-joined run of every step.
pub(crate) fn progress(i: usize, n: usize) {
    let mut err = std::io::stderr();
    if err.is_terminal() {
        let _ = write!(err, "\rfetching issues {i}/{n}");
        let _ = err.flush();
        if i == n {
            let _ = writeln!(err);
        }
    } else if i == n {
        let _ = writeln!(err, "fetching issues {i}/{n}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::demo::fixture;

    fn issue(updated_at: &str) -> Fetched {
        Fetched::Issue {
            title: "t".into(),
            body: "b".into(),
            updated_at: updated_at.into(),
        }
    }

    #[test]
    fn an_edited_or_missing_issue_is_skipped_and_counted() {
        let pack = fixture::pack();
        let items = &pack.case.items;
        let rep = fetch_all(
            items,
            |it| {
                Ok(match it.id.as_str() {
                    "1000" => issue(&it.updated_at),
                    "2000" => issue("2026-01-01T00:00:00Z"),
                    _ => Fetched::Missing,
                })
            },
            |_, _| {},
        )
        .expect("fetch");
        assert_eq!(rep.texts.len(), 1);
        assert!(rep.texts.contains_key("1000"));
        assert_eq!((rep.changed, rep.missing, rep.total), (1, 1, 3));
        assert_eq!(rep.rate_limited_after, None);
    }

    /// After a rate-limit refusal every further request would be refused too: stop, and say how far
    /// it got.
    #[test]
    fn a_rate_limit_stops_fetching_and_reports_how_many_were_fetched() {
        let pack = fixture::pack();
        let mut calls = 0;
        let rep = fetch_all(
            &pack.case.items,
            |it| {
                calls += 1;
                Ok(if it.id == "1000" {
                    issue(&it.updated_at)
                } else {
                    Fetched::RateLimited
                })
            },
            |_, _| {},
        )
        .expect("fetch");
        assert_eq!(calls, 2, "no request after the refusal");
        assert_eq!(rep.rate_limited_after, Some(1));
        assert_eq!(rep.texts.len(), 1);
        let rest: Vec<&str> = pack.case.items[1..].iter().map(|i| i.id.as_str()).collect();
        assert_eq!(rep.unfetched, rest, "every item the limit withheld");
        let t = IssueText::link("o/r", rest[0]);
        assert!(t
            .body
            .contains(&format!("https://github.com/o/r/issues/{}", rest[0])));
    }

    #[test]
    fn progress_is_reported_per_item() {
        let pack = fixture::pack();
        let mut seen = Vec::new();
        fetch_all(
            &pack.case.items,
            |_| Ok(Fetched::Missing),
            |i, n| seen.push((i, n)),
        )
        .expect("fetch");
        assert_eq!(seen, vec![(1, 3), (2, 3), (3, 3)]);
    }

    #[test]
    fn rate_limit_statuses() {
        assert!(is_rate_limit(403) && is_rate_limit(429));
        assert!(!is_rate_limit(404) && !is_rate_limit(200));
    }
}
