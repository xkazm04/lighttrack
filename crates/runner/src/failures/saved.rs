//! Every usable model answer, on disk the moment it arrives.
//!
//! This file is what makes a stopped run cheap to resume: Ctrl-C, a spent budget, a dead API and a
//! crash all leave it intact, and the next run finds each answer by what was asked. The key covers
//! the model, the instructions, the material and the answer's shape, so a changed trace or an
//! edited list is a different question and is asked again. Only usable answers are kept; a failed
//! one is retried.
//!
//! The answers quote production traffic, so the directory ignores itself in git.

use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

/// Where the files live, under the directory the runner is started in.
pub(crate) const DIR: &str = ".lighttrack/failures";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct SavedAnswer {
    pub(crate) value: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) cost_usd: Option<f64>,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Line {
    Answer {
        key: String,
        #[serde(flatten)]
        answer: SavedAnswer,
    },
    /// The traces a `propose` run chose. Kept so a resumed run reads the same ones: traces that
    /// settled meanwhile would change every later grouping question, and each would be paid again.
    Picks { run: String, traces: Vec<String> },
    /// The run delivered its draft; the next one chooses afresh.
    Done { run: String },
}

pub(crate) struct Saved {
    path: PathBuf,
    answers: Mutex<HashMap<String, SavedAnswer>>,
    picks: HashMap<String, Vec<String>>,
    file: Mutex<Option<File>>,
}

/// The first 16 hex digits of a sha256 over `parts`, length-prefixed so no two lists collide.
pub(crate) fn digest(parts: &[&str]) -> String {
    let mut h = Sha256::new();
    for p in parts {
        h.update((p.len() as u64).to_le_bytes());
        h.update(p.as_bytes());
    }
    h.finalize()[..8]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

impl Saved {
    /// Read `<dir>/<name>.jsonl`; a missing file is an empty one. A line that does not parse (the
    /// half-written last line of a killed run) costs one repeated question, not the run.
    pub(crate) fn load(dir: &Path, name: &str) -> Result<Saved> {
        let safe: String = name
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '_' {
                    c
                } else {
                    '-'
                }
            })
            .collect();
        let path = dir.join(format!("{safe}.jsonl"));
        let text = match std::fs::read_to_string(&path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
        };
        let (mut answers, mut picks) = (HashMap::new(), HashMap::new());
        for line in text.lines() {
            match serde_json::from_str(line) {
                Ok(Line::Answer { key, answer }) => {
                    answers.insert(key, answer);
                }
                Ok(Line::Picks { run, traces }) => {
                    picks.insert(run, traces);
                }
                Ok(Line::Done { run }) => {
                    picks.remove(&run);
                }
                Err(_) => {}
            }
        }
        Ok(Saved {
            path,
            answers: Mutex::new(answers),
            picks,
            file: Mutex::new(None),
        })
    }

    /// Open the file for appending. Called before the first paid call, so an unwritable directory
    /// is found while it is still free.
    pub(crate) fn open(&self) -> Result<()> {
        let at = || format!("opening {}", self.path.display());
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir).with_context(at)?;
            let ignore = dir.join(".gitignore");
            if !ignore.exists() {
                std::fs::write(ignore, "*\n").with_context(at)?;
            }
        }
        let torn = std::fs::read(&self.path).is_ok_and(|b| b.last().is_some_and(|c| *c != b'\n'));
        let mut f = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
            .with_context(at)?;
        if torn {
            f.write_all(b"\n").with_context(at)?;
        }
        *self.file.lock().unwrap_or_else(|e| e.into_inner()) = Some(f);
        Ok(())
    }

    fn append(&self, line: &Line) -> Result<()> {
        let mut text = serde_json::to_string(line)?;
        text.push('\n');
        match self.file.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
            // One write per line: a kill leaves whole lines, or one torn last one.
            Some(f) => f
                .write_all(text.as_bytes())
                .with_context(|| format!("writing {}", self.path.display())),
            None => anyhow::bail!("{} is not open for writing", self.path.display()),
        }
    }

    pub(crate) fn get(&self, key: &str) -> Option<SavedAnswer> {
        self.answers
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(key)
            .cloned()
    }

    pub(crate) fn put(&self, key: String, answer: SavedAnswer) -> Result<()> {
        self.answers
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(key.clone(), answer.clone());
        self.append(&Line::Answer { key, answer })
    }

    pub(crate) fn picks(&self, run: &str) -> Option<&[String]> {
        self.picks.get(run).map(Vec::as_slice)
    }

    pub(crate) fn save_picks(&self, run: &str, traces: &[String]) -> Result<()> {
        self.append(&Line::Picks {
            run: run.into(),
            traces: traces.to_vec(),
        })
    }

    pub(crate) fn done(&self, run: &str) -> Result<()> {
        self.append(&Line::Done { run: run.into() })
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }
}

#[cfg(test)]
mod tests {
    use super::super::testkit::TempDir;
    use super::*;
    use serde_json::json;

    fn answer(n: u64) -> SavedAnswer {
        SavedAnswer {
            value: json!({ "n": n }),
            cost_usd: Some(0.25),
        }
    }

    #[test]
    fn a_torn_last_line_costs_one_answer_and_the_next_run_appends_cleanly() {
        let dir = TempDir::new("saved-torn");
        let s = Saved::load(&dir.0, "p/n").expect("load");
        s.open().expect("open");
        s.put("a".into(), answer(1)).expect("put");
        drop(s);
        let path = dir.0.join("p-n.jsonl");
        let mut torn = std::fs::read_to_string(&path).expect("read");
        torn.push_str(r#"{"kind":"answer","key":"b","va"#);
        std::fs::write(&path, torn).expect("write");

        let s = Saved::load(&dir.0, "p/n").expect("load");
        assert_eq!(s.get("a").expect("kept").value["n"], 1);
        assert!(s.get("b").is_none());
        s.open().expect("open");
        s.put("c".into(), answer(3)).expect("put");
        drop(s);
        let s = Saved::load(&dir.0, "p/n").expect("load");
        assert!(s.get("a").is_some() && s.get("c").is_some());
        let ignore = std::fs::read_to_string(dir.0.join(".gitignore")).expect("ignore");
        assert_eq!(ignore, "*\n", "saved answers quote traffic");
    }

    #[test]
    fn picks_last_until_their_run_is_done() {
        let dir = TempDir::new("saved-picks");
        let s = Saved::load(&dir.0, "x").expect("load");
        s.open().expect("open");
        s.save_picks("r", &["t1".into()]).expect("save");
        assert_eq!(
            Saved::load(&dir.0, "x").expect("load").picks("r"),
            Some(&["t1".to_string()][..])
        );
        s.done("r").expect("done");
        assert_eq!(Saved::load(&dir.0, "x").expect("load").picks("r"), None);
    }
}
