//! The default `exec` runner: a local container, one per case.
//!
//! Chosen over the remote sandbox as the default because on four of the five open questions
//! docs/BENCHMARK_FRAMEWORK.md §3d records, a local container is the stronger answer:
//!
//! | §3d open question | here |
//! | --- | --- |
//! | #1 price | no vendor price at all, so `--max-cost` keeps its meaning |
//! | #2 cold start | local, small, and measurable rather than an undocumented round trip |
//! | #3 egress | **closed** — `--network=none`, rather than "assume the code reaches the internet" |
//! | #5 data residency | dissolves; nothing leaves the machine |
//!
//! What it gives up is container isolation instead of VM isolation, and one machine's worth of
//! capacity. For code a model wrote against a task *we* declared, `--network=none` plus memory, CPU
//! and PID caps on a disposable container is proportionate. It stops being proportionate if a case's
//! input is attacker-influenced — which §1's "sample datasets from real production events" makes
//! possible — and that is the day [`super::ContreeCli`] earns its beta access.

use std::process::Command;

use crate::{Determinism, EngineError, Result};

use super::{spawn_with_timeout, tail_str, SandboxJob, SandboxRunner, PREFLIGHT_TIMEOUT, TAIL};

/// Memory ceiling per case. Generous for a test suite, far below anything that would disturb the
/// host — a runaway allocation in generated code is a normal failure mode, not an exotic one.
const MEMORY: &str = "512m";
/// CPU ceiling per case. One core keeps a hot loop from starving the judge calls running beside it.
const CPUS: &str = "1";
/// Process ceiling per case: a fork bomb is a plausible thing for generated code to be.
const PIDS: &str = "256";
/// The unprivileged uid:gid the candidate runs as; fixture images declare the same `USER`.
const SANDBOX_UID: u32 = 10001;
/// Size of each writable tmpfs. Counts against the container's memory limit.
const TMPFS_SIZE: &str = "64m";

/// Runs each case in a disposable local container.
#[derive(Debug, Clone)]
pub struct DockerCli {
    /// Binary name or absolute path. Not assumed present: a missing binary is a named, loud error.
    pub bin: String,
}

impl Default for DockerCli {
    fn default() -> Self {
        DockerCli {
            bin: "docker".to_string(),
        }
    }
}

impl DockerCli {
    fn container_name(&self, id: &str) -> String {
        format!("lt-exec-{id}")
    }
}

impl DockerCli {
    /// Every argument after `docker`, in order. Split from [`SandboxRunner::run`] so the container
    /// posture is a value a test can compare, not a property of a spawned process.
    pub(crate) fn run_args(&self, job: &SandboxJob<'_>) -> Vec<String> {
        let mut a: Vec<String> = vec![
            "run".into(),
            "--rm".into(),
            // The candidate arrives on stdin rather than through a bind mount. That is not a
            // stylistic choice: this repository's primary host is Windows, where translating a host
            // path into a Linux container is a reliable source of breakage, and a mount would also
            // have to be read-only to stop the candidate rewriting itself. Piping needs neither.
            "-i".into(),
            // Closes §3d's open question #3 outright rather than documenting it as a risk.
            "--network=none".into(),
            format!("--memory={MEMORY}"),
            format!("--cpus={CPUS}"),
            format!("--pids-limit={PIDS}"),
            // Model-written code is not trusted with root, with capabilities, or with the image's
            // filesystem: an unprivileged numeric user (forced even if the image forgot a USER), no
            // capabilities, no setuid escalation, and a read-only root. The only writable places are
            // the tmpfs mounts below, so the grader baked into the image cannot be edited.
            format!("--user={SANDBOX_UID}:{SANDBOX_UID}"),
            "--cap-drop=ALL".into(),
            "--security-opt=no-new-privileges".into(),
            "--read-only".into(),
        ];
        // The candidate's directory is a fresh tmpfs, so it must not hold anything the image bakes
        // in (the fixture keeps its grader elsewhere). A write at `/` has no directory to mount
        // over and fails loudly rather than opening the root.
        if let Some(dir) = guest_dir(job.guest_path).filter(|d| *d != "/") {
            a.push(tmpfs(dir, "0755"));
        }
        a.push(tmpfs("/tmp", "1777"));
        // Named so a timeout can remove the container; `--rm` alone does not help when the
        // client is killed, because the daemon keeps running what it was told to run.
        a.push("--name".into());
        a.push(self.container_name(job.id));
        // Literal fixture values only. The host environment is never forwarded, so there is no path
        // by which a provider or admin key reaches model-written code.
        for (k, v) in job.env {
            a.push("-e".into());
            a.push(format!("{k}={v}"));
        }
        a.push(job.image.to_string());
        a.extend(["/bin/sh".into(), "-c".into(), entry_script(job)]);
        a
    }
}

fn tmpfs(dir: &str, mode: &str) -> String {
    format!("--tmpfs={dir}:rw,nosuid,nodev,size={TMPFS_SIZE},uid={SANDBOX_UID},gid={SANDBOX_UID},mode={mode}")
}

impl SandboxRunner for DockerCli {
    fn run(&self, job: &SandboxJob<'_>) -> std::io::Result<std::process::Output> {
        let name = self.container_name(job.id);
        let mut c = Command::new(&self.bin);
        c.args(self.run_args(job));

        let bin = self.bin.clone();
        spawn_with_timeout(c, Some(job.candidate), job.timeout, "docker", move || {
            // The client is dead; the container is not. Reap it, or a timing-out benchmark leaves
            // one stopped container per case behind.
            let _ = Command::new(&bin)
                .arg("rm")
                .arg("-f")
                .arg(&name)
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status();
        })
    }

    fn preflight(&self) -> Result<()> {
        let mut c = Command::new(&self.bin);
        c.arg("version").arg("--format").arg("{{.Server.Version}}");
        let out = spawn_with_timeout(c, None, PREFLIGHT_TIMEOUT, "docker", || {}).map_err(|e| {
            EngineError::Other(format!(
                "the rubric has an `exec` dimension but `{}` could not be started ({e}). Install \
                 Docker, or pass --contree-bin/--sandbox contree to use the remote runner.",
                self.bin
            ))
        })?;
        if !out.status.success() {
            // The overwhelmingly common case, and worth naming precisely: the CLI is installed and
            // the daemon is not running. "docker: command not found" and "cannot connect to the
            // daemon" are different problems with different fixes.
            return Err(EngineError::Other(format!(
                "the rubric has an `exec` dimension but the Docker daemon is not reachable — the \
                 CLI is installed and the engine is not running. Start Docker Desktop (or the \
                 daemon) and try again. Detail: {}",
                tail_str(&String::from_utf8_lossy(&out.stderr), TAIL)
            )));
        }
        Ok(())
    }

    fn determinism(&self, image: &str) -> Determinism {
        // A digest names one immutable image forever; a tag is a moving pointer. Only the first can
        // honestly claim a re-run reproduces.
        if image.contains("@sha256:") {
            Determinism::Exact
        } else {
            Determinism::BestEffort
        }
    }

    fn name(&self) -> &'static str {
        "docker"
    }
}

/// The shell the container runs: take the candidate from stdin, put it where the rubric said, then
/// run the sentinel-wrapped command.
///
/// `mkdir -p` because the rubric's `write` path may name a directory the image does not have, and a
/// missing directory should be a loud harness failure rather than a silent write to nowhere.
/// The directory part of an absolute guest path; `None` for a path with no `/`.
fn guest_dir(path: &str) -> Option<&str> {
    path.rsplit_once('/')
        .map(|(d, _)| if d.is_empty() { "/" } else { d })
}

fn entry_script(job: &SandboxJob<'_>) -> String {
    let dir = guest_dir(job.guest_path).unwrap_or("/");
    format!(
        "set -e; mkdir -p '{dir}'; cat > '{path}'; set +e; {script}",
        path = job.guest_path,
        script = job.script
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::time::Duration;

    fn job<'a>(env: &'a BTreeMap<String, String>, script: &'a str) -> SandboxJob<'a> {
        SandboxJob {
            id: "abc123",
            image: "lt-py:v1",
            guest_path: "/work/solution.py",
            candidate: "print(1)",
            script,
            env,
            timeout: Duration::from_secs(30),
        }
    }

    /// The exact container posture, asserted at the argv rather than described in a comment: a
    /// candidate is model-written code, so it runs unprivileged, with no capabilities, on a
    /// read-only root, writing only to a tmpfs over its own directory.
    #[test]
    fn the_container_is_unprivileged_read_only_and_networkless() {
        let mut env = BTreeMap::new();
        env.insert("K".to_string(), "v".to_string());
        let args = DockerCli::default().run_args(&job(&env, "pytest -q"));
        let expect = [
            "run",
            "--rm",
            "-i",
            "--network=none",
            "--memory=512m",
            "--cpus=1",
            "--pids-limit=256",
            "--user=10001:10001",
            "--cap-drop=ALL",
            "--security-opt=no-new-privileges",
            "--read-only",
            "--tmpfs=/work:rw,nosuid,nodev,size=64m,uid=10001,gid=10001,mode=0755",
            "--tmpfs=/tmp:rw,nosuid,nodev,size=64m,uid=10001,gid=10001,mode=1777",
            "--name",
            "lt-exec-abc123",
            "-e",
            "K=v",
            "lt-py:v1",
            "/bin/sh",
            "-c",
        ];
        assert_eq!(&args[..args.len() - 1], expect, "{args:?}");
        assert!(args.last().unwrap().contains("cat > '/work/solution.py'"));
        for forbidden in ["--privileged", "--user=0", "--user=root", "--network=host"] {
            assert!(!args.iter().any(|a| a == forbidden), "{forbidden}");
        }
    }

    /// A write path at `/` has no directory to mount a tmpfs over; the root stays read-only and
    /// the write fails loudly as a harness error instead of the root being opened up.
    #[test]
    fn a_root_level_write_path_does_not_make_the_root_writable() {
        let env = BTreeMap::new();
        let mut j = job(&env, "true");
        j.guest_path = "/solution.py";
        let args = DockerCli::default().run_args(&j);
        assert!(args.iter().any(|a| a == "--read-only"));
        assert!(
            !args.iter().any(|a| a.starts_with("--tmpfs=/:")),
            "{args:?}"
        );
    }

    #[test]
    fn the_entry_script_places_the_candidate_then_runs_the_command() {
        let env = BTreeMap::new();
        let s = entry_script(&job(&env, "pytest -q; printf X"));
        assert!(s.contains("mkdir -p '/work'"), "{s}");
        assert!(s.contains("cat > '/work/solution.py'"), "{s}");
        assert!(
            s.find("cat >").unwrap() < s.find("pytest").unwrap(),
            "the candidate must be in place before the command runs: {s}"
        );
        assert!(
            s.contains("set +e"),
            "the command must be allowed to fail so the sentinel still prints: {s}"
        );
    }

    /// A `write` path at the filesystem root must not produce `mkdir -p ''`.
    #[test]
    fn a_root_level_write_path_does_not_produce_an_empty_mkdir() {
        let env = BTreeMap::new();
        let mut j = job(&env, "true");
        j.guest_path = "/solution.py";
        let s = entry_script(&j);
        assert!(s.contains("mkdir -p '/'"), "{s}");
        assert!(!s.contains("mkdir -p ''"), "{s}");
    }

    #[test]
    fn only_a_digest_pin_claims_exact_reproducibility() {
        let d = DockerCli::default();
        assert_eq!(d.determinism("lt-py:v1"), Determinism::BestEffort);
        assert_eq!(
            d.determinism("lt-py@sha256:0123456789abcdef"),
            Determinism::Exact
        );
    }

    #[test]
    fn the_runner_names_itself_for_the_audit_trail() {
        assert_eq!(DockerCli::default().name(), "docker");
    }

    /// Not a style preference: an unreachable daemon and a missing binary have different fixes, and
    /// the message has to say which one happened.
    #[test]
    fn preflight_distinguishes_a_missing_binary_from_a_dead_daemon() {
        let missing = DockerCli {
            bin: "definitely-not-a-real-binary-xyz".into(),
        };
        let e = missing.preflight().expect_err("no binary").to_string();
        assert!(e.contains("could not be started"), "{e}");
        assert!(!e.contains("not reachable"), "wrong diagnosis: {e}");
    }
}
