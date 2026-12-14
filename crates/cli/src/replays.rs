//! `lt replays` (track residue, M32) — read recorded-traffic replays.
//!
//! Read verbs only. A replay needs an engine to ask the candidate and a judge to score both arms,
//! and this CLI is an HTTP client: `lt-runner replay` runs one, these show what it recorded.

use anyhow::Result;
use reqwest::Method;

use crate::cli::{Cli, ReplaysCmd};
use crate::http::call;
use crate::query::encode as urlencode;

pub(crate) fn run(cli: &Cli, action: &ReplaysCmd) -> Result<()> {
    match action {
        ReplaysCmd::List {
            project,
            name,
            limit,
        } => call(
            cli,
            Method::GET,
            &list_path(project.as_deref(), name.as_deref(), *limit),
            None,
            "list_replays",
        ),
        ReplaysCmd::Show { id, project } => call(
            cli,
            Method::GET,
            &show_path(id, project.as_deref()),
            None,
            "get_replay",
        ),
    }
}

fn list_path(project: Option<&str>, name: Option<&str>, limit: usize) -> String {
    let mut path = format!("/v1/replays?limit={limit}");
    for (key, v) in [("project", project), ("name", name)] {
        if let Some(v) = v {
            path.push_str(&format!("&{key}={}", urlencode(v)));
        }
    }
    path
}

fn show_path(id: &str, project: Option<&str>) -> String {
    let mut path = format!("/v1/replays/{}", urlencode(id));
    if let Some(p) = project {
        path.push_str(&format!("?project={}", urlencode(p)));
    }
    path
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    #[test]
    fn the_paths_carry_only_what_was_asked() {
        assert_eq!(list_path(None, None, 50), "/v1/replays?limit=50");
        assert_eq!(
            list_path(Some("p 1"), Some("triage"), 5),
            "/v1/replays?limit=5&project=p%201&name=triage"
        );
        assert_eq!(show_path("run-1", None), "/v1/replays/run-1");
        assert_eq!(show_path("run-1", Some("p")), "/v1/replays/run-1?project=p");
    }

    #[test]
    fn the_verb_tree_parses_list_and_show() {
        let cli = Cli::try_parse_from(["lt", "replays", "list", "--name", "triage"]).expect("list");
        match cli.cmd {
            crate::cli::Cmd::Replays {
                action: ReplaysCmd::List { name, limit, .. },
            } => assert_eq!((name.as_deref(), limit), (Some("triage"), 50)),
            _ => panic!("wrong subcommand"),
        }
        let cli = Cli::try_parse_from(["lt", "replays", "show", "run-1", "--project", "p"])
            .expect("show");
        match cli.cmd {
            crate::cli::Cmd::Replays {
                action: ReplaysCmd::Show { id, project },
            } => assert_eq!((id.as_str(), project.as_deref()), ("run-1", Some("p"))),
            _ => panic!("wrong subcommand"),
        }
        // There is no `lt replays run`: this CLI has no engine.
        assert!(Cli::try_parse_from(["lt", "replays", "run"]).is_err());
    }
}
