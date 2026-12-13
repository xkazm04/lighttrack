//! One diagnostic line, how it prints, and how a list of them folds into an exit code.

use serde_json::{json, Value};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Status {
    Ok,
    Warn,
    Fail,
}

impl Status {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Status::Ok => "ok",
            Status::Warn => "warn",
            Status::Fail => "fail",
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Check {
    pub(crate) status: Status,
    pub(crate) name: &'static str,
    pub(crate) detail: String,
    /// The exact command or step that clears a warn/fail. An `ok` carries none.
    pub(crate) fix: Option<String>,
}

impl Check {
    pub(crate) fn ok(name: &'static str, detail: impl Into<String>) -> Self {
        Check {
            status: Status::Ok,
            name,
            detail: detail.into(),
            fix: None,
        }
    }

    pub(crate) fn warn(
        name: &'static str,
        detail: impl Into<String>,
        fix: impl Into<String>,
    ) -> Self {
        Check {
            status: Status::Warn,
            name,
            detail: detail.into(),
            fix: Some(fix.into()),
        }
    }

    pub(crate) fn fail(
        name: &'static str,
        detail: impl Into<String>,
        fix: impl Into<String>,
    ) -> Self {
        Check {
            status: Status::Fail,
            name,
            detail: detail.into(),
            fix: Some(fix.into()),
        }
    }
}

/// Wide enough for the longest check name, so the detail column lines up.
const NAME_WIDTH: usize = 7;

/// `ok    api      detail`, plus an indented `-> fix:` line for a warn or fail.
pub(crate) fn render(c: &Check) -> String {
    let mut line = format!(
        "{:<4}  {:<NAME_WIDTH$}  {}",
        c.status.as_str(),
        c.name,
        c.detail
    );
    if let Some(fix) = c.fix.as_deref().filter(|_| c.status != Status::Ok) {
        line.push_str(&format!("\n      -> fix: {fix}"));
    }
    line
}

/// 1 if anything failed. A warning is something to know, not something broken, so it never fails
/// a script that gates on `lt doctor`.
pub(crate) fn exit_code(checks: &[Check]) -> i32 {
    i32::from(checks.iter().any(|c| c.status == Status::Fail))
}

pub(crate) fn to_json(checks: &[Check]) -> Value {
    Value::Array(
        checks
            .iter()
            .map(|c| {
                json!({
                    "status": c.status.as_str(),
                    "check": c.name,
                    "detail": c.detail,
                    "fix": c.fix,
                })
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_ok_line_has_no_fix_and_aligned_columns() {
        let line = render(&Check::ok("api", "http://h up"));
        assert_eq!(line, "ok    api      http://h up");
    }

    #[test]
    fn a_warn_or_fail_line_carries_its_fix_underneath() {
        let line = render(&Check::fail("runner", "not on PATH", "install lt-runner"));
        assert_eq!(
            line,
            "fail  runner   not on PATH\n      -> fix: install lt-runner"
        );
        let line = render(&Check::warn("auth", "dev mode", "enforce it"));
        assert!(line.starts_with("warn  auth     dev mode\n"), "{line}");
        assert!(line.ends_with("-> fix: enforce it"), "{line}");
    }

    #[test]
    fn warnings_do_not_fail_the_exit_code_but_one_fail_does() {
        assert_eq!(exit_code(&[]), 0);
        let warned = [Check::ok("api", "up"), Check::warn("auth", "dev", "x")];
        assert_eq!(exit_code(&warned), 0);
        let failed = [Check::ok("api", "up"), Check::fail("key", "bad", "x")];
        assert_eq!(exit_code(&failed), 1);
    }

    #[test]
    fn json_names_every_field_and_a_null_fix_on_ok() {
        let v = to_json(&[
            Check::ok("api", "up"),
            Check::warn("auth", "dev", "enforce"),
        ]);
        assert_eq!(v[0]["status"], "ok");
        assert_eq!(v[0]["check"], "api");
        assert!(v[0]["fix"].is_null());
        assert_eq!(v[1]["fix"], "enforce");
    }
}
