//! Hold `docs/compare/README.md` — the public comparison against other eval tools — to its evidence
//! contract, so a claim on it cannot outlive the thing it cites.
//!
//! A comparison page is read by someone who cannot check it, so its honesty is enforced on the
//! producing side (public-claim provenance). What this guard enforces:
//!
//! 1. **Every relative link resolves.** A LightTrack cell cites the doc, test or source file that
//!    proves it; a renamed file turns the claim into a dangling one, and the build says so.
//! 2. **Every footnote is defined and used**, and every definition is either a repo-relative link
//!    (a claim about LightTrack) or an `https://` source with a `checked YYYY-MM-DD` date (a claim
//!    about another tool, which can change after we read it).
//! 3. **Matrix cells use the closed vocabulary** `Yes` / `Partial` / `Not documented`. There is no
//!    bare "No": absence from another tool's docs is what we observed, not what is true.
//!
//! `include_str!` so a moved or deleted page is a build error, not a skipped check.

use std::collections::BTreeSet;
use std::path::Path;

const PAGE: &str = include_str!("../../../docs/compare/README.md");
const PAGE_DIR: &str = "../../docs/compare";

const VOCABULARY: [&str; 3] = ["Yes", "Partial", "Not documented"];

/// `(target)` of every inline `[text](target)` link outside fenced code.
fn links(md: &str) -> Vec<&str> {
    let mut out = Vec::new();
    for line in md.lines() {
        let mut rest = line;
        while let Some(i) = rest.find("](") {
            let after = &rest[i + 2..];
            let Some(end) = after.find(')') else { break };
            out.push(&after[..end]);
            rest = &after[end..];
        }
    }
    out
}

/// Footnote ids referenced in the body (`[^id]` not followed by `:`).
fn references(md: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for line in md.lines().filter(|l| !l.starts_with("[^")) {
        let mut rest = line;
        while let Some(i) = rest.find("[^") {
            let after = &rest[i + 2..];
            let Some(end) = after.find(']') else { break };
            out.insert(after[..end].to_string());
            rest = &after[end..];
        }
    }
    out
}

/// `(id, body)` of every footnote definition line `[^id]: body`.
fn definitions(md: &str) -> Vec<(String, &str)> {
    md.lines()
        .filter_map(|l| l.strip_prefix("[^"))
        .filter_map(|l| {
            let end = l.find("]:")?;
            Some((l[..end].to_string(), l[end + 2..].trim()))
        })
        .collect()
}

/// Body cells (first column excluded) of the capability matrix: the first table whose header row
/// starts with `| Capability`.
fn matrix_cells(md: &str) -> Vec<String> {
    let mut lines = md.lines().skip_while(|l| !l.starts_with("| Capability"));
    let _header = lines.next();
    let _rule = lines.next();
    lines
        .take_while(|l| l.starts_with('|'))
        .flat_map(|row| {
            row.trim_matches('|')
                .split('|')
                .skip(1)
                .map(|c| c.trim().to_string())
                .collect::<Vec<_>>()
        })
        .collect()
}

fn is_dated(body: &str) -> bool {
    body.split("checked ").skip(1).any(|tail| {
        let d = tail.as_bytes();
        d.len() >= 10
            && d[..4].iter().all(u8::is_ascii_digit)
            && d[4] == b'-'
            && d[5..7].iter().all(u8::is_ascii_digit)
            && d[7] == b'-'
            && d[8..10].iter().all(u8::is_ascii_digit)
    })
}

#[test]
fn every_relative_link_resolves() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join(PAGE_DIR);
    let broken: Vec<&str> = links(PAGE)
        .into_iter()
        .filter(|t| !t.starts_with("http") && !t.starts_with('#'))
        .filter(|t| {
            let path = t.split('#').next().unwrap_or(t);
            !dir.join(path).exists()
        })
        .collect();
    assert!(
        broken.is_empty(),
        "docs/compare/README.md cites repo paths that do not exist (a renamed file left a claim \
         without its evidence): {broken:?}"
    );
}

#[test]
fn footnotes_are_defined_used_and_sourced() {
    let defs = definitions(PAGE);
    let defined: BTreeSet<String> = defs.iter().map(|(id, _)| id.clone()).collect();
    let used = references(PAGE);
    let undefined: Vec<_> = used.difference(&defined).collect();
    let unused: Vec<_> = defined.difference(&used).collect();
    assert!(
        undefined.is_empty(),
        "footnotes used but not defined: {undefined:?}"
    );
    assert!(
        unused.is_empty(),
        "footnotes defined but never cited: {unused:?}"
    );

    let unsourced: Vec<&String> = defs
        .iter()
        .filter(|(_, body)| {
            let external = body.contains("https://");
            let internal = links(body).iter().any(|t| !t.starts_with("http"));
            !(internal || (external && is_dated(body)))
        })
        .map(|(id, _)| id)
        .collect();
    assert!(
        unsourced.is_empty(),
        "every footnote cites a repo path, or an https:// source with `checked YYYY-MM-DD` \
         (another tool's docs change after we read them): {unsourced:?}"
    );
}

#[test]
fn matrix_cells_use_the_closed_vocabulary() {
    let cells = matrix_cells(PAGE);
    assert!(!cells.is_empty(), "no `| Capability` matrix found");
    let off: Vec<&String> = cells
        .iter()
        .filter(|c| !VOCABULARY.iter().any(|v| c.starts_with(v)))
        .collect();
    assert!(
        off.is_empty(),
        "matrix cells must start with one of {VOCABULARY:?} — absence from another tool's docs is \
         `Not documented`, never `No`: {off:?}"
    );
}

#[test]
fn the_parsers_see_what_they_claim_to() {
    let md = "| Capability | A | B |\n|---|---|---|\n| x | Yes[^a] | Not documented[^b] |\n\n\
              [^a]: [proof](../x.md)\n[^b]: https://e.com checked 2026-12-14\n";
    assert_eq!(matrix_cells(md), vec!["Yes[^a]", "Not documented[^b]"]);
    assert_eq!(references(md).len(), 2);
    assert_eq!(definitions(md).len(), 2);
    assert!(is_dated("https://e.com checked 2026-12-14"));
    assert!(!is_dated("https://e.com checked recently"));
}
