//! Which list traces are tagged against, and the refusal to use one nobody has frozen.

use anyhow::{bail, Context, Result};
use lighttrack_core::{FailureTaxonomy, TaxonomyStatus};

use super::saved::digest;
use super::source::listing;
use crate::cli::Cli;
use crate::http::get;

/// Every list of `project`. Any failure names what is missing: an API without these routes answers
/// 404 and a store without them 501, and neither gets better by trying again.
pub(crate) fn list(
    cli: &Cli,
    http: &reqwest::blocking::Client,
    project: &str,
) -> Result<Vec<FailureTaxonomy>> {
    let path = format!("/v1/failure-taxonomies?project={project}");
    let lists: Vec<FailureTaxonomy> = listing(cli, http, &path, "taxonomies").context(
        "reading the project's failure-mode lists. 404 means this API is too old to have them, \
         501 that its store cannot keep them (SQLite and Postgres can)",
    )?;
    // The API ignores a parameter it does not know, and another project's list must not be used.
    if let Some(t) = lists.iter().find(|t| t.project_id != project) {
        bail!(
            "asked for the lists of '{project}' and got one of '{}': this API does not filter as \
             expected",
            t.project_id
        );
    }
    Ok(lists)
}

/// The list to tag with: `id`, or the project's newest frozen one.
pub(crate) fn resolve(
    cli: &Cli,
    http: &reqwest::blocking::Client,
    project: &str,
    id: Option<&str>,
) -> Result<FailureTaxonomy> {
    if let Some(id) = id {
        let t: FailureTaxonomy = get(cli, http, &format!("/v1/failure-taxonomies/{id}"))
            .with_context(|| format!("reading failure-mode list {id}"))?;
        if t.project_id != project {
            bail!(
                "list {id} belongs to project '{}', not '{project}'",
                t.project_id
            );
        }
        return usable(t, Origin::Api);
    }
    newest_frozen(list(cli, http, project)?, project)
}

fn newest_frozen(lists: Vec<FailureTaxonomy>, project: &str) -> Result<FailureTaxonomy> {
    let (frozen, drafts): (Vec<_>, Vec<_>) = lists
        .into_iter()
        .partition(|t| t.status == TaxonomyStatus::Frozen);
    if let Some(t) = frozen
        .into_iter()
        .max_by_key(|t| (t.frozen_at, t.created_at))
    {
        return usable(t, Origin::Api);
    }
    match drafts.into_iter().max_by_key(|t| t.created_at) {
        Some(d) => usable(d, Origin::Api),
        None => bail!(
            "project '{project}' has no failure-mode list yet. Write one with `lt-runner failures \
             propose --project {project} --name <name>`"
        ),
    }
}

/// The list in a file: a draft written by `propose --out` and frozen by hand.
pub(crate) fn from_file(path: &str) -> Result<FailureTaxonomy> {
    let raw = std::fs::read_to_string(path).with_context(|| format!("reading {path}"))?;
    let mut t: FailureTaxonomy =
        serde_json::from_str(&raw).with_context(|| format!("{path} is not a failure-mode list"))?;
    if t.id.is_empty() {
        // No server named it, so its content does: an edited list is a different one.
        t.id = format!("file:{}", digest(&[&serde_json::to_string(&t.modes)?]));
    }
    usable(t, Origin::File)
}

#[derive(Clone, Copy)]
enum Origin {
    Api,
    File,
}

/// Refuse a draft. Its definitions can still change, and a tag under a definition that changed
/// later is a count of something else.
fn usable(t: FailureTaxonomy, origin: Origin) -> Result<FailureTaxonomy> {
    if t.status != TaxonomyStatus::Frozen {
        let how = match origin {
            Origin::Api => format!(
                "Read it with `lt failures show {0}`, then freeze it with `lt failures freeze {0}` \
                 (POST /v1/failure-taxonomies/{0}/freeze, needs a manage key)",
                t.id
            ),
            Origin::File => "Read it, then set \"status\" to \"frozen\" in the file".into(),
        };
        bail!(
            "failure-mode list '{}' v{} is a draft, and only a frozen list can tag traces. {how}",
            t.name,
            t.version
        );
    }
    if t.modes.is_empty() {
        bail!(
            "failure-mode list '{}' v{} holds no modes",
            t.name,
            t.version
        );
    }
    Ok(t)
}
