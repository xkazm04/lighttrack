//! Where the pack's files come from. Compiled in by default, so a release binary needs nothing on
//! disk; `LIGHTTRACK_DEMO_PACK_DIR` (dev/test only) reads the same relative paths from a directory
//! instead, so a freshly exported recording can be smoke-tested before it is bundled into a build.

use std::path::Path;

use anyhow::{bail, Context, Result};

use super::pack::{parse_with, Loaded};

pub(crate) const PACK_DIR_ENV: &str = "LIGHTTRACK_DEMO_PACK_DIR";

const CASE: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../cases/issue-triage/case.json"
));
const RUBRIC: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../cases/issue-triage/rubric.json"
));
const RECORDING: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../cases/issue-triage/recording.json"
));

/// Every other file a recording may name, by its path relative to the case directory, so a release
/// binary needs nothing on disk. A judge added to the pack adds its files here.
const EMBEDDED: &[(&str, &str)] = &[
    // The run's own judge names the benchmark rubric.
    ("rubric.json", RUBRIC),
    (
        "judges/issue-only.json",
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../cases/issue-triage/judges/issue-only.json"
        )),
    ),
    (
        "judges/sig-map.json",
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../cases/issue-triage/judges/sig-map.json"
        )),
    ),
    (
        "sig-map.md",
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../cases/issue-triage/sig-map.md"
        )),
    ),
];

pub(crate) fn load() -> Result<Loaded> {
    match std::env::var(PACK_DIR_ENV) {
        Ok(dir) if !dir.trim().is_empty() => load_dir(Path::new(dir.trim())),
        _ => parse_with(CASE, RUBRIC, RECORDING, &embedded),
    }
}

fn embedded(path: &str) -> Result<String> {
    match EMBEDDED.iter().find(|(p, _)| *p == path) {
        Some((_, text)) => Ok((*text).to_string()),
        None => bail!("this build embeds no pack file '{path}'"),
    }
}

pub(crate) fn load_dir(dir: &Path) -> Result<Loaded> {
    let read = |f: &str| {
        let p = dir.join(f);
        std::fs::read_to_string(&p).with_context(|| format!("reading {}", p.display()))
    };
    parse_with(
        &read("case.json")?,
        &read("rubric.json")?,
        &read("recording.json")?,
        &read,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every embedded name is a file the loader can serve: a typo in the table would otherwise
    /// surface only when a /2 recording is bundled.
    #[test]
    fn every_embedded_file_is_served_by_its_relative_path() {
        for (path, text) in EMBEDDED {
            assert_eq!(embedded(path).expect(path), *text);
        }
        assert!(embedded("judges/nope.json").is_err());
    }
}

#[cfg(test)]
mod bundled_tests {
    use super::*;

    /// The pack a release ships, not a fixture: a recording that names a file the binary does not
    /// embed stops `lt demo` on every user's first run.
    #[test]
    fn the_bundled_pack_loads_with_every_file_its_judges_name() {
        let Loaded::Ready(p) = parse_with(CASE, RUBRIC, RECORDING, &embedded).expect("loads")
        else {
            panic!("the bundled recording is pending");
        };
        assert_eq!(
            p.recording.results.len(),
            p.case.items.len() * p.recording.targets.len()
        );
        for j in p.judges.iter().skip(1) {
            let n = p
                .recording
                .results
                .iter()
                .filter(|r| r.verdict_of(&j.key).is_some());
            assert_eq!(n.count(), p.recording.results.len(), "judge {}", j.key);
        }
    }
}
