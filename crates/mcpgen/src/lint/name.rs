//! `MF-NAME-01` (portable tool names) and `MF-NAME-02` (unique, one shared prefix).
//!
//! The portable alphabet is the intersection of MCP's (which allows `.`) and the providers' that
//! the tool lane runs on. OpenAI's Chat Completions reference, read 2026-12-14
//! (https://developers.openai.com/api/reference/resources/chat): "Must be a-z, A-Z, 0-9, or contain
//! underscores and dashes, with a maximum length of 64." The Claude API forbids `.` too. So a name
//! over 64 characters is an **error** here, not a warning: the eval lane could not send it.

use std::collections::{BTreeMap, BTreeSet};

use regex::Regex;

use super::ToolView;
use crate::finding::{Finding, Severity};

pub(crate) const MAX_NAME: usize = 64;

pub(super) fn names(views: &[ToolView]) -> Vec<Finding> {
    let re = Regex::new("^[A-Za-z0-9_-]+$").expect("static regex");
    let mut out = Vec::new();
    for v in views {
        if !re.is_match(v.name) {
            out.push(Finding::new(
                "MF-NAME-01",
                Severity::Error,
                v.name,
                "tool names may use only A-Z a-z 0-9 _ - (MCP allows `.`, the Claude and OpenAI \
                 APIs do not)",
            ));
        } else if v.name.len() > MAX_NAME {
            out.push(Finding::new(
                "MF-NAME-01",
                Severity::Error,
                v.name,
                format!(
                    "{} characters; OpenAI-shaped providers refuse function names over {MAX_NAME}",
                    v.name.len()
                ),
            ));
        }
    }
    let prefixes: BTreeSet<&str> = views
        .iter()
        .map(|v| v.name.split(['_', '-', '.']).next().unwrap_or(v.name))
        .collect();
    if prefixes.len() > 1 {
        out.push(Finding::new(
            "MF-NAME-02",
            Severity::Warn,
            "tools",
            format!(
                "tool names do not share one service prefix ({}); a client with several servers \
                 loaded tells them apart by prefix (`acme_…`)",
                prefixes.into_iter().collect::<Vec<_>>().join(", ")
            ),
        ));
    }
    out
}

/// `MF-NAME-02` (error): a name listed twice. A catalog refuses this at parse time; a plan is a
/// working file and is linted instead.
pub(super) fn duplicates<'a>(names: impl Iterator<Item = &'a str>) -> Vec<Finding> {
    let mut count: BTreeMap<&str, usize> = BTreeMap::new();
    for n in names {
        *count.entry(n).or_default() += 1;
    }
    count
        .into_iter()
        .filter(|(_, c)| *c > 1)
        .map(|(n, c)| {
            Finding::new(
                "MF-NAME-02",
                Severity::Error,
                n,
                format!("the name is used by {c} tools; names must be unique"),
            )
        })
        .collect()
}
