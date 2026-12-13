//! Is `lt-runner` — the process that actually invokes the judge — on PATH, and is it the same
//! release as this `lt`?

use std::path::{Path, PathBuf};
use std::process::Command;

use super::check::Check;
use super::credentials::find_on_path;

const INSTALL_FIX: &str = "install lt-runner beside lt and put it on PATH: README \"Install\" \
     (prebuilt binaries / container), or from a checkout `cargo build --release -p \
     lighttrack-runner`";

pub(crate) fn check() -> Check {
    let names: &[&str] = if cfg!(windows) {
        &["lt-runner.exe"]
    } else {
        &["lt-runner"]
    };
    let path = std::env::var("PATH").ok();
    let found = find_on_path(path.as_deref(), names, &|p: &Path| p.is_file());
    let reported = found.as_deref().and_then(reported_version);
    verdict(
        found.as_deref(),
        reported.as_deref(),
        super::probe::LT_VERSION,
    )
}

/// `lt-runner --version` prints `lt-runner X.Y.Z`; a build without the flag exits non-zero, which
/// is "unknown", not "mismatched".
fn reported_version(bin: &Path) -> Option<String> {
    let out = Command::new(bin).arg("--version").output().ok()?;
    if !out.status.success() {
        return None;
    }
    String::from_utf8_lossy(&out.stdout)
        .split_whitespace()
        .last()
        .map(str::to_string)
}

pub(crate) fn verdict(found: Option<&Path>, reported: Option<&str>, ours: &str) -> Check {
    let Some(bin) = found.map(PathBuf::from) else {
        return Check::warn(
            "runner",
            "lt-runner is not on PATH (only judging needs it; tracking and `lt demo` do not)",
            INSTALL_FIX,
        );
    };
    match reported {
        Some(v) if v == ours => Check::ok("runner", format!("{} {v}", bin.display())),
        Some(v) => Check::warn(
            "runner",
            format!("{} is {v}, this lt is {ours}", bin.display()),
            format!("install matching releases: {INSTALL_FIX}"),
        ),
        None => Check::ok(
            "runner",
            format!(
                "{} (version not reported: it has no --version; this lt is {ours})",
                bin.display()
            ),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::doctor::check::Status;

    #[test]
    fn absent_runner_warns_with_the_install_step() {
        let c = verdict(None, None, "1.0.0");
        assert_eq!(c.status, Status::Warn);
        assert!(c
            .fix
            .as_deref()
            .is_some_and(|f| f.contains("lighttrack-runner")));
    }

    #[test]
    fn version_skew_warns_and_a_match_is_ok() {
        let bin = Path::new("/bin/lt-runner");
        assert_eq!(
            verdict(Some(bin), Some("1.0.0"), "1.0.0").status,
            Status::Ok
        );
        let skew = verdict(Some(bin), Some("0.9.0"), "1.0.0");
        assert_eq!(skew.status, Status::Warn);
        assert!(skew.detail.contains("0.9.0") && skew.detail.contains("1.0.0"));
    }

    #[test]
    fn an_unreported_version_is_not_called_a_mismatch() {
        let c = verdict(Some(Path::new("/bin/lt-runner")), None, "1.0.0");
        assert_eq!(c.status, Status::Ok);
        assert!(c.detail.contains("not reported"));
    }
}
