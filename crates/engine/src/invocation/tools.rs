//! The tool allowlist: what each mode always gets, and which specs count as read-only.
//!
//! The direction of the default matters more than the list does. A tool spec we do not recognise is
//! treated as **write-capable**, so a new or misspelled tool is rejected from a read-only scan
//! rather than quietly admitted — the failure mode of a too-strict allowlist is a build error, and
//! of a too-lenient one, an edited repository.

use super::{Invocation, Mode};

/// The tools a [`Mode::ReadonlyScan`] always gets. Anything else must be named by the caller and
/// must pass [`is_readonly_tool`].
pub const READONLY_BASE_TOOLS: &[&str] = &["Read", "Glob", "Grep", "LS"];

/// Non-`Bash` tools that read but never write.
const READONLY_TOOL_NAMES: &[&str] = &["Read", "Glob", "Grep", "LS", "NotebookRead"];

/// Tools that read but send data off the machine (a fetched URL or a search query is an
/// exfiltration channel), so they need an explicit [`Invocation::allow_network`] opt-in.
const NETWORK_TOOL_NAMES: &[&str] = &["WebFetch", "WebSearch"];

/// Whether a tool spec can only read, with no network opt-in.
#[cfg(test)]
pub(crate) fn is_readonly_tool(tool: &str) -> bool {
    is_readonly_tool_net(tool, false)
}

/// Whether a tool spec can only read; `allow_network` additionally admits the web tools.
pub(crate) fn is_readonly_tool_net(tool: &str, allow_network: bool) -> bool {
    if let Some(rest) = tool.strip_prefix("Bash(") {
        return rest
            .strip_suffix(')')
            .is_some_and(super::bash_spec::is_readonly_bash);
    }
    READONLY_TOOL_NAMES.contains(&tool) || (allow_network && NETWORK_TOOL_NAMES.contains(&tool))
}

/// The final allowlist for this invocation: the mode's base set plus the caller's extras,
/// deduplicated and order-stable so the argv is comparable across runs (and testable).
pub(crate) fn allowlist(inv: &Invocation<'_>) -> Vec<String> {
    if inv.mode == Mode::Generate {
        return Vec::new();
    }
    let mut out: Vec<String> = Vec::new();
    if inv.mode == Mode::ReadonlyScan {
        out.extend(READONLY_BASE_TOOLS.iter().map(|t| t.to_string()));
    }
    for t in &inv.allowed_tools {
        if !out.iter().any(|x| x == t) {
            out.push(t.clone());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_recognised_read_only_specs_pass() {
        for good in [
            "Read",
            "Glob",
            "Grep",
            "LS",
            "Bash(git status:*)",
            "Bash(git diff --stat)",
        ] {
            assert!(is_readonly_tool(good), "{good} should be read-only");
        }
        for bad in [
            "Write",
            "Edit",
            "Task",
            "NotebookEdit",
            "Bash(git push:*)",
            "Bash(rm -rf:*)",
            "Bash(npm install:*)",
            "Reader", // near-miss: not the tool, not admitted
        ] {
            assert!(!is_readonly_tool(bad), "{bad} should not be read-only");
        }
    }

    /// Every bypass the prefix match used to admit, one string each. All red on the old code.
    #[test]
    fn known_bypasses_are_refused() {
        for bad in [
            "Bash(find:*)",               // -delete / -exec under a wildcard
            "Bash(find . -delete)",       // literal writing flag
            "Bash(find . -exec rm {} ;)", // literal exec (also metachar-free but -exec)
            "Bash(ls && rm -rf .)",       // chained command
            "Bash(ls; rm -rf .)",
            "Bash(ls | tee out)",
            "Bash(cat x > y)",
            "Bash(cat < x)",
            "Bash(cat $(id))",
            "Bash(cat `id`)",
            "Bash(lsblk)",        // "ls" prefix without a word boundary
            "Bash(tailscale up)", // "tail" prefix
            "Bash(catalog)",
            "Bash(git showx)", // "git show" prefix
            "Bash(git status-evil)",
            "Bash(rg:*)", // --pre runs a program
            "Bash(rg --pre ./evil x)",
            "Bash(git diff:*)", // --output=<path> writes
            "Bash(git log:*)",
            "Bash(git show:*)",
            "Bash(git diff --output=x)",
            "Bash(git log --output x)",
            "Bash(git -c core.pager=evil log)", // global option before the subcommand
            "Bash(git --git-dir=/x log)",
            "Bash(git log * --output=x)",
            "WebFetch", // network egress is opt-in
            "WebSearch",
        ] {
            assert!(!is_readonly_tool(bad), "{bad} must not be read-only");
        }
    }

    #[test]
    fn exact_safe_shapes_and_wildcard_safe_programs_pass() {
        for good in [
            "Bash(git log --oneline -n 20)",
            "Bash(git diff)",
            "Bash(git diff --stat HEAD)",
            "Bash(git show HEAD)",
            "Bash(git status:*)",
            "Bash(git blame:*)",
            "Bash(git ls-files:*)",
            "Bash(ls:*)",
            "Bash(cat:*)",
            "Bash(grep:*)",
            "Bash(find . -name x)",
            "Bash(rg foo)",
        ] {
            assert!(is_readonly_tool(good), "{good} should be read-only");
        }
        assert!(is_readonly_tool_net("WebFetch", true));
        assert!(!is_readonly_tool_net("Write", true));
    }

    #[test]
    fn the_base_set_is_added_once_and_extras_keep_their_order() {
        let inv = Invocation::readonly_scan("x", "m")
            .with_cwd("/repo")
            .with_allowed_tools(["Read", "Bash(git log:*)", "WebFetch"]);
        assert_eq!(
            allowlist(&inv),
            vec!["Read", "Glob", "Grep", "LS", "Bash(git log:*)", "WebFetch"]
        );
        // A generate run gets none, even if one were somehow set.
        assert!(allowlist(&Invocation::generate("x", "m")).is_empty());
        // An edit run gets no base set — its permission mode is the gate, not an allowlist.
        let edit = Invocation::edit("x", "m")
            .with_cwd("/repo")
            .with_permission_mode(Some("acceptEdits"))
            .with_allowed_tools(["Write"]);
        assert_eq!(allowlist(&edit), vec!["Write"]);
    }
}
