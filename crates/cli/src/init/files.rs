//! What `lt init` writes into the directory, and the rule that it never overwrites without
//! `--force`.

use std::fs::OpenOptions;
use std::io::{self, Write};
use std::path::Path;
use std::process::Command;

pub(crate) const ENV_FILE: &str = ".env.lighttrack";
pub(crate) const RUBRIC_FILE: &str = "rubric.example.json";

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    Created,
    Overwritten,
    /// Already there and `--force` was not given; left untouched.
    Skipped,
}

/// Write `contents` to `path` unless it exists and `force` is off. Without `force` the create is
/// exclusive, so a file that appears between the check and the write is still not clobbered.
pub(crate) fn write_file(path: &Path, contents: &str, force: bool) -> io::Result<Outcome> {
    if !force {
        return match OpenOptions::new().write(true).create_new(true).open(path) {
            Ok(mut f) => {
                f.write_all(contents.as_bytes())?;
                Ok(Outcome::Created)
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Ok(Outcome::Skipped),
            Err(e) => Err(e),
        };
    }
    let existed = path.exists();
    std::fs::write(path, contents)?;
    Ok(if existed {
        Outcome::Overwritten
    } else {
        Outcome::Created
    })
}

/// `.env.lighttrack`: the three variables the SDKs and `lt` read. With a key in it, this file is the
/// only copy of that secret.
pub(crate) fn env_contents(url: &str, project: &str, key: Option<&str>) -> String {
    let mut s = String::from("# Written by `lt init`. Read by the LightTrack SDKs and by `lt`.\n");
    match key {
        Some(_) => s.push_str(
            "# LIGHTTRACK_KEY below is an ingest-only key and this file is its ONLY copy:\n\
             # keep it out of git. Lost it? `lt --key <admin-key> keys create --project <id> \
             --name app --scope ingest`.\n",
        ),
        None => s.push_str(
            "# No key: the API runs in dev mode, which accepts any request. Under\n\
             # LIGHTTRACK_AUTH_MODE=enforced, rerun `lt --key <admin-key> init --force` to mint one.\n",
        ),
    }
    s.push_str(&format!(
        "LIGHTTRACK_URL={url}\nLIGHTTRACK_PROJECT={project}\n"
    ));
    if let Some(k) = key {
        s.push_str(&format!("LIGHTTRACK_KEY={k}\n"));
    }
    s
}

/// A starter rubric in the shape README's "Your first judged score" walks through: weighted
/// dimensions, anchored levels, and a gating floor on the one that must not slip.
pub(crate) const RUBRIC_EXAMPLE: &str = r#"{
  "name": "support-quality",
  "threshold": 0.8,
  "dimensions": [
    {
      "key": "correctness",
      "description": "Every factual claim is right and supported by the input.",
      "weight": 3.0,
      "floor": 0.5,
      "anchors": [
        "1.0 = fully correct & verifiable",
        "0.5 = one minor error",
        "0 = wrong or unsupported"
      ]
    },
    {
      "key": "completeness",
      "description": "Answers every part of the question.",
      "weight": 2.0
    },
    {
      "key": "concision",
      "description": "No filler, no restating the question.",
      "weight": 1.0
    }
  ]
}
"#;

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum GitIgnored {
    Yes,
    No,
    NotARepo,
    /// `git` could not be run, or answered something unexpected.
    Unknown(String),
}

/// Ask git itself rather than parsing `.gitignore`: nested ignores, global excludes and
/// `info/exclude` all count, and only git knows how they combine.
pub(crate) fn git_ignored(dir: &Path, file: &str) -> GitIgnored {
    let mut cmd = Command::new("git");
    for k in lighttrack_core::git_env::GIT_REPO_ENV {
        cmd.env_remove(k);
    }
    let out = cmd
        .arg("-C")
        .arg(dir)
        .args(["check-ignore", "-q", file])
        .output();
    match out {
        Err(e) => GitIgnored::Unknown(format!("git not runnable: {e}")),
        Ok(o) => match o.status.code() {
            Some(0) => GitIgnored::Yes,
            Some(1) => GitIgnored::No,
            Some(128) => GitIgnored::NotARepo,
            other => GitIgnored::Unknown(format!("git check-ignore exited {other:?}")),
        },
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    /// A per-test scratch dir under the OS temp dir; removed by the test when it is done.
    fn scratch(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir =
            std::env::temp_dir().join(format!("lt-init-{tag}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("scratch dir");
        dir
    }

    #[test]
    fn an_existing_file_is_skipped_without_force_and_replaced_with_it() {
        let dir = scratch("skip");
        let path = dir.join(ENV_FILE);
        assert_eq!(
            write_file(&path, "one", false).expect("w1"),
            Outcome::Created
        );
        assert_eq!(
            write_file(&path, "two", false).expect("w2"),
            Outcome::Skipped
        );
        assert_eq!(std::fs::read_to_string(&path).expect("r"), "one");
        assert_eq!(
            write_file(&path, "three", true).expect("w3"),
            Outcome::Overwritten
        );
        assert_eq!(std::fs::read_to_string(&path).expect("r"), "three");
        let fresh = dir.join(RUBRIC_FILE);
        assert_eq!(
            write_file(&fresh, "{}", true).expect("w4"),
            Outcome::Created
        );
        std::fs::remove_dir_all(&dir).expect("cleanup");
    }

    #[test]
    fn the_env_file_carries_a_key_line_only_when_one_was_minted() {
        let with = env_contents("http://h", "p1", Some("lt_ab_cd"));
        assert!(with.contains("LIGHTTRACK_PROJECT=p1\n"));
        assert!(with.contains("LIGHTTRACK_KEY=lt_ab_cd\n") && with.contains("ONLY copy"));
        let without = env_contents("http://h", "p1", None);
        assert!(!without.contains("LIGHTTRACK_KEY="));
        assert!(without.contains("dev mode"));
    }

    #[test]
    fn the_example_rubric_is_valid_json_with_three_dimensions() {
        let v: serde_json::Value = serde_json::from_str(RUBRIC_EXAMPLE).expect("json");
        assert_eq!(v["dimensions"].as_array().map(Vec::len), Some(3));
    }
}
