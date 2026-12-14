//! Running the harness on one task: the posture it runs under, and what its failures mean.
//!
//! **Posture (O5, D-residue-8).** The harness runs through the engine's one invocation seam in
//! `Mode::Edit`, with the workspace as its working directory and permission mode `acceptEdits`:
//! file edits inside the workspace are accepted without a prompt, and nothing else is. On top of
//! that the host shells are **denied by name** ([`DENIED_TOOLS`]). A deny outranks every allow
//! rule, including one in a `.claude/settings.json` the target's own config overlays — which is
//! the case that matters here, because the settings are part of what is under test and must not
//! be able to grant the run a shell. `bypassPermissions` is never used.
//!
//! What this does not do is make the run hermetic: the harness reads the operator's user-level
//! configuration like any seat run, and an MCP server named in the overlaid config is a process
//! on this host. Only the *check* is sandboxed.

use std::path::Path;
use std::time::Duration;

use lighttrack_core::BenchTarget;
use lighttrack_engine::invocation::{self, Invocation};
use lighttrack_engine::{names_spent_seat, EngineConfig, EngineError, RawOutcome};

/// The permission mode of every agent run. Edit acceptance, and nothing wider.
pub(crate) const PERMISSION_MODE: &str = "acceptEdits";

/// Tools denied outright: the two ways the harness reaches a host shell.
pub(crate) const DENIED_TOOLS: &[&str] = &["Bash", "PowerShell"];

/// The invocation for one task, as a value — so the posture is something a test compares.
pub(crate) fn invocation<'a>(
    prompt: &'a str,
    model: &'a str,
    effort: Option<&'a str>,
    workspace: &Path,
    timeout: Duration,
) -> Invocation<'a> {
    Invocation::edit(prompt, model)
        .with_cwd(workspace)
        .with_permission_mode(Some(PERMISSION_MODE))
        .with_disallowed_tools(DENIED_TOOLS.iter().copied())
        .with_effort(effort)
        .with_timeout(timeout)
}

/// Run the harness on `prompt` in `workspace`. `Ok` only for a run that finished cleanly.
pub(crate) fn run(
    engine: &EngineConfig,
    target: &BenchTarget,
    prompt: &str,
    workspace: &Path,
    timeout: Duration,
) -> lighttrack_engine::Result<RawOutcome> {
    let effort = target.resolved_effort().map(|e| e.as_str());
    let inv = invocation(prompt, target.bare_model(), effort, workspace, timeout);
    match invocation::run(&engine.claude(), &inv) {
        Ok(out) if out.ok() => Ok(out),
        Ok(out) => Err(reported(&out)),
        // The seam wraps an edit run's failure as "its edits MAY have been applied", so nobody
        // re-runs it on a half-edited tree. This tree is thrown away with the cell, so the wrapper
        // has nothing left to protect and would only hide the cause's class — a spent seat must
        // read as a spent seat, not as a terminal failure of the target.
        Err(EngineError::MaybeApplied { cause }) => Err(seat_or(*cause)),
        Err(e) => Err(e),
    }
}

/// A well-formed envelope that reports an error: a spent seat if it says so, else the harness's
/// own failure, with its words.
fn reported(out: &RawOutcome) -> EngineError {
    let said = if out.text.trim().is_empty() {
        out.stderr.trim()
    } else {
        out.text.trim()
    };
    if names_spent_seat(&out.text) || names_spent_seat(&out.stderr) {
        return spent(said);
    }
    let tail: String = said.chars().take(400).collect();
    EngineError::Other(format!(
        "the harness reported an error (subtype `{}`, exit_ok={}): {tail}",
        out.subtype, out.exit_ok
    ))
}

fn seat_or(cause: EngineError) -> EngineError {
    let said = cause.to_string();
    if names_spent_seat(&said) {
        return spent(&said);
    }
    cause
}

fn spent(detail: &str) -> EngineError {
    EngineError::SeatExhausted {
        who: "claude-code".to_string(),
        detail: detail.chars().take(400).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lighttrack_engine::FailureClass;
    use serde_json::json;

    fn outcome(text: &str, stderr: &str, exit_ok: bool, is_error: bool) -> RawOutcome {
        RawOutcome {
            text: text.to_string(),
            json: None,
            model: "sonnet".to_string(),
            cost_usd: None,
            input_tokens: None,
            output_tokens: None,
            latency_ms: None,
            raw: json!({}),
            exit_ok,
            is_error,
            subtype: "error_during_execution".to_string(),
            stderr: stderr.to_string(),
        }
    }

    /// The posture, pinned: edit acceptance in the workspace, both shells denied, never bypass.
    #[test]
    fn the_agent_posture_is_edit_acceptance_with_the_shell_denied() {
        let inv = invocation(
            "do the task",
            "sonnet",
            Some("high"),
            Path::new("/ws"),
            Duration::from_secs(5),
        );
        assert_eq!(inv.mode, invocation::Mode::Edit);
        assert_eq!(inv.permission_mode, Some("acceptEdits"));
        assert_eq!(inv.cwd.as_deref(), Some(Path::new("/ws")));
        assert_eq!(inv.disallowed_tools, ["Bash", "PowerShell"]);
        assert!(inv.allowed_tools.is_empty(), "nothing is pre-approved");
        assert!(!inv.allow_bypass_permissions);
        assert!(!inv.bare, "--bare would skip the very files under test");
        invocation::validate(&inv).expect("the seam accepts this posture");
    }

    #[test]
    fn a_reported_usage_limit_is_a_spent_seat_not_a_failed_target() {
        for (text, stderr) in [
            ("Claude AI usage limit reached|1765000000", ""),
            ("", "Please run /login"),
        ] {
            let e = reported(&outcome(text, stderr, false, true));
            assert!(matches!(e.class(), FailureClass::Exhausted { .. }), "{e:?}");
        }
        let e = reported(&outcome("could not finish", "", true, true));
        assert_eq!(e.class(), FailureClass::Terminal, "{e:?}");
        assert!(e.to_string().contains("error_during_execution"), "{e}");
    }

    #[test]
    fn the_maybe_applied_wrapper_does_not_hide_a_spent_seat() {
        let nz = |stderr: &str| EngineError::NonZero {
            code: 1,
            stderr: stderr.to_string(),
        };
        assert!(matches!(
            seat_or(nz("Claude usage limit reached")),
            EngineError::SeatExhausted { .. }
        ));
        // Anything else keeps its own class: a crash is still a crash.
        assert!(matches!(
            seat_or(nz("segfault")),
            EngineError::NonZero { .. }
        ));
    }
}
