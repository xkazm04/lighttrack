//! Test support for agent targets: a fixture repository, a **fake harness**, and a stub sandbox.
//!
//! No test in this crate runs the real `claude`: a harness run spends a seat. The fake is a real
//! executable the engine's seam spawns exactly as it spawns the CLI — argv, stdin, cwd — so the
//! posture is observed through the spawn rather than asserted about a value. It:
//!
//! - writes its cwd to `<fixture>/bin/runs/<workspace>.txt`, so a test can count the runs and
//!   check every workspace is gone;
//! - saves the prompt (stdin) to `prompt.txt` and its argv to `argv.txt` in the workspace, so both
//!   show up in the patch;
//! - copies the overlaid `CLAUDE.md` to `applied.txt` and appends a line to `src/lib.txt` — the
//!   "canned edit", which differs by config;
//! - on a prompt containing `SEAT-STOP`, prints a usage-limit line to stderr and exits 1, the way
//!   a spent seat ends a run.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{ExitStatus, Output};
use std::sync::Mutex;

use lighttrack_engine::{Determinism, SandboxJob, SandboxRunner};

use super::workspace::git;

/// A prompt containing this makes the fake harness stop like a spent seat.
pub(crate) const SEAT_STOP: &str = "SEAT-STOP";

/// A temp directory holding `repo/` (a git repository with one commit) and `bin/` (the harness).
pub(crate) struct Fixture {
    dir: PathBuf,
}

impl Fixture {
    pub(crate) fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("lt-agent-fx-{}", lighttrack_core::new_id()));
        let fx = Fixture { dir };
        std::fs::create_dir_all(fx.repo().join("src")).expect("fixture repo");
        std::fs::create_dir_all(fx.dir.join("bin").join("runs")).expect("fixture bin");
        fx.git(&["init", "-q"]);
        for (k, v) in [
            ("user.name", "fixture"),
            ("user.email", "fixture@example.invalid"),
            ("commit.gpgsign", "false"),
            ("core.autocrlf", "false"),
        ] {
            fx.git(&["config", k, v]);
        }
        fx.write("src/lib.txt", "one\ntwo\n");
        fx.write("CLAUDE.md", "GOOD config\n");
        fx.write(".gitignore", "ignored/\n");
        fx.commit("base");
        fx.write_harness();
        fx
    }

    pub(crate) fn repo(&self) -> PathBuf {
        self.dir.join("repo")
    }

    pub(crate) fn git(&self, args: &[&str]) -> String {
        git(&self.repo(), args).unwrap_or_else(|e| panic!("fixture: {e}"))
    }

    pub(crate) fn write(&self, rel: &str, content: &str) {
        let p = self.repo().join(rel);
        std::fs::create_dir_all(p.parent().expect("parent")).expect("dir");
        std::fs::write(p, content).expect("write");
    }

    /// Commit everything; returns the new commit's sha.
    pub(crate) fn commit(&self, message: &str) -> String {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "-m", message]);
        self.git(&["rev-parse", "HEAD"]).trim().to_string()
    }

    /// How many worktrees git knows of. `1` is the repository itself and nothing else.
    pub(crate) fn worktrees(&self) -> usize {
        self.git(&["worktree", "list", "--porcelain"])
            .lines()
            .filter(|l| l.starts_with("worktree "))
            .count()
    }

    /// The workspace every harness run so far ran in.
    pub(crate) fn runs(&self) -> Vec<PathBuf> {
        std::fs::read_dir(self.dir.join("bin").join("runs"))
            .expect("runs dir")
            .map(|e| {
                let text = std::fs::read_to_string(e.expect("entry").path()).expect("run file");
                PathBuf::from(text.trim())
            })
            .collect()
    }

    /// Path of the fake harness, for `EngineConfig::claude_bin`.
    pub(crate) fn harness(&self) -> String {
        let name = if cfg!(windows) { "fake.cmd" } else { "fake.sh" };
        self.dir
            .join("bin")
            .join(name)
            .to_string_lossy()
            .into_owned()
    }

    fn write_harness(&self) {
        let envelope = r#"{"type":"result","subtype":"success","is_error":false,"result":"done","total_cost_usd":0.01,"usage":{"input_tokens":10,"output_tokens":5}}"#;
        #[cfg(windows)]
        let script = [
            "@echo off",
            "setlocal",
            "for %%I in (\"%CD%\\..\") do set \"WS=%%~nxI\"",
            ">\"%~dp0runs\\%WS%.txt\" echo %CD%",
            "findstr \"^\" > prompt.txt",
            &format!("findstr /c:\"{SEAT_STOP}\" prompt.txt >nul"),
            "if not errorlevel 1 goto stop",
            ">argv.txt echo %*",
            "if exist CLAUDE.md (copy /y CLAUDE.md applied.txt >nul) else (>applied.txt echo no-config)",
            ">>src\\lib.txt echo edited by the harness",
            &format!("echo {envelope}"),
            "exit /b 0",
            ":stop",
            "echo Claude usage limit reached 1>&2",
            "exit /b 1",
            "",
        ]
        .join("\r\n");
        #[cfg(not(windows))]
        let script = [
            "#!/bin/sh",
            "d=$(dirname \"$0\")",
            "pwd > \"$d/runs/$(basename \"$(dirname \"$PWD\")\").txt\"",
            "cat > prompt.txt",
            &format!("if grep -q {SEAT_STOP} prompt.txt; then echo 'Claude usage limit reached' >&2; exit 1; fi"),
            "echo \"$*\" > argv.txt",
            "if [ -f CLAUDE.md ]; then cp CLAUDE.md applied.txt; else echo no-config > applied.txt; fi",
            "echo 'edited by the harness' >> src/lib.txt",
            &format!("echo '{envelope}'"),
            "",
        ]
        .join("\n");
        let path = PathBuf::from(self.harness());
        std::fs::write(&path, script).expect("harness script");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// What one sandbox job was handed.
#[derive(Debug, Clone)]
pub(crate) struct SeenJob {
    pub(crate) env: BTreeMap<String, String>,
    pub(crate) candidate: String,
    pub(crate) guest_path: String,
}

/// A sandbox that runs nothing: it records each job and answers through the real sentinel, so the
/// engine's own classifier turns the answer into a verdict.
///
/// The verdict rule stands in for a task's check: a case whose `env` says `TASK=strict` passes
/// only when the patch carries the `GOOD` config; every other case passes.
#[derive(Debug, Default)]
pub(crate) struct StubSandbox {
    pub(crate) jobs: Mutex<Vec<SeenJob>>,
}

impl SandboxRunner for StubSandbox {
    fn run(&self, job: &SandboxJob<'_>) -> std::io::Result<Output> {
        self.jobs.lock().expect("lock").push(SeenJob {
            env: job.env.clone(),
            candidate: job.candidate.to_string(),
            guest_path: job.guest_path.to_string(),
        });
        let strict = job.env.get("TASK").is_some_and(|t| t == "strict");
        let code = i32::from(strict && !job.candidate.contains("GOOD config"));
        Ok(Output {
            status: ExitStatus::default(),
            // The line the engine's wrapper would have printed inside the sandbox.
            stdout: format!("checked\n__LT_EXIT_{}__:{code}\n", job.id).into_bytes(),
            stderr: Vec::new(),
        })
    }

    fn preflight(&self) -> lighttrack_engine::Result<()> {
        Ok(())
    }

    fn determinism(&self, _image: &str) -> Determinism {
        Determinism::BestEffort
    }

    fn name(&self) -> &'static str {
        "stub"
    }
}

/// The path of a file inside a workspace, for a test that reads one before the workspace goes.
pub(crate) fn read(ws: &Path, rel: &str) -> String {
    std::fs::read_to_string(ws.join(rel)).unwrap_or_else(|e| panic!("reading {rel}: {e}"))
}
