//! `MF-DESC-01` (a description that says what, when, limits and params) and `MF-DESC-02`
//! (confusable siblings).

use std::collections::BTreeSet;

use lighttrack_core::ToolCatalog;

use super::ToolView;
use crate::finding::{Finding, Severity};

/// Token-Jaccard at or above which two descriptions are "confusable".
pub const CONFUSABLE_JACCARD: f64 = 0.6;
const MIN_SENTENCES: usize = 3;

/// Words every description shares and that say nothing about which tool to pick.
const STOP: &[&str] = &[
    "the",
    "and",
    "for",
    "with",
    "this",
    "that",
    "from",
    "into",
    "when",
    "call",
    "calls",
    "tool",
    "returns",
    "return",
    "its",
    "are",
    "not",
    "any",
    "all",
    "can",
    "one",
    "use",
    "page",
    "next",
    "cursor",
    "nextcursor",
    "result",
    "read",
    "only",
    "does",
    "change",
    "anything",
    "argument",
    "required",
    "requires",
    "again",
    "has",
    "data",
    "server",
    "it",
];

pub(super) fn descriptions(views: &[ToolView]) -> Vec<Finding> {
    let mut out = Vec::new();
    for v in views {
        let d = v.description.trim();
        if d.is_empty() {
            out.push(Finding::new(
                "MF-DESC-01",
                Severity::Error,
                v.name,
                "no description: a model picks tools by reading it",
            ));
        } else if sentences(d) < MIN_SENTENCES {
            out.push(Finding::new(
                "MF-DESC-01",
                Severity::Warn,
                v.name,
                format!(
                    "{} sentence(s); write at least {MIN_SENTENCES}: what it does, when to use it \
                     (and when not), its limits, and what the arguments mean",
                    sentences(d)
                ),
            ));
        }
    }
    let pairs = pairs(views.iter().map(|v| (v.name, v.description)));
    for (a, b, j) in pairs {
        out.push(Finding::new(
            "MF-DESC-02",
            Severity::Warn,
            format!("{a} ~ {b}"),
            format!(
                "descriptions overlap (token Jaccard {j:.2} ≥ {CONFUSABLE_JACCARD}); say how they \
                 differ, or `evals init` will test this pair for confusion"
            ),
        ));
    }
    out
}

/// Confusable tool pairs in a catalog, `(a, b, jaccard)` with `a < b`, sorted. `evals init` writes
/// one case slot per pair.
pub fn confusable_pairs(cat: &ToolCatalog) -> Vec<(String, String, f64)> {
    pairs(
        cat.tools
            .iter()
            .map(|t| (t.name.as_str(), t.description.as_str())),
    )
    .into_iter()
    .map(|(a, b, j)| (a.to_string(), b.to_string(), j))
    .collect()
}

fn pairs<'a>(items: impl Iterator<Item = (&'a str, &'a str)>) -> Vec<(&'a str, &'a str, f64)> {
    let toks: Vec<(&str, BTreeSet<String>)> = items.map(|(n, d)| (n, tokens(d))).collect();
    let mut out = Vec::new();
    for i in 0..toks.len() {
        for j in (i + 1)..toks.len() {
            let (a, ta) = &toks[i];
            let (b, tb) = &toks[j];
            if a == b {
                // A duplicated name is MF-NAME-02's finding, not a confusable pair.
                continue;
            }
            let union = ta.union(tb).count();
            if union == 0 {
                continue;
            }
            let jac = ta.intersection(tb).count() as f64 / union as f64;
            if jac >= CONFUSABLE_JACCARD {
                let (x, y) = if a <= b { (*a, *b) } else { (*b, *a) };
                out.push((x, y, jac));
            }
        }
    }
    out.sort_by(|p, q| p.0.cmp(q.0).then(p.1.cmp(q.1)));
    out
}

fn tokens(d: &str) -> BTreeSet<String> {
    d.split(|c: char| !c.is_ascii_alphanumeric())
        .map(str::to_lowercase)
        .filter(|w| w.len() >= 3 && !STOP.contains(&w.as_str()))
        .collect()
}

/// Sentences: runs of text ended by `.`, `!` or `?` followed by whitespace or the end.
pub(crate) fn sentences(d: &str) -> usize {
    let chars: Vec<char> = d.chars().collect();
    let mut n = 0;
    let mut has_text = false;
    for (i, c) in chars.iter().enumerate() {
        if c.is_alphanumeric() {
            has_text = true;
        }
        let end =
            matches!(c, '.' | '!' | '?') && chars.get(i + 1).is_none_or(|n| n.is_whitespace());
        if end && has_text {
            n += 1;
            has_text = false;
        }
    }
    n + usize::from(has_text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sentences_are_counted_by_terminal_punctuation() {
        assert_eq!(sentences("Find pets. By status! Paged?"), 3);
        assert_eq!(sentences("Uses v1.2 of the API"), 1);
        assert_eq!(sentences(""), 0);
    }

    #[test]
    fn near_identical_descriptions_pair_up_and_distinct_ones_do_not() {
        let p = pairs(
            [
                ("a_find", "Find pets by status in the store inventory."),
                ("a_list", "List pets by status in the store inventory."),
                ("a_order", "Place an order for a pet with payment."),
            ]
            .into_iter(),
        );
        assert_eq!(p.len(), 1);
        assert_eq!((p[0].0, p[0].1), ("a_find", "a_list"));
    }
}
