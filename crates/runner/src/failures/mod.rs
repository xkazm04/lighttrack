//! `lt-runner failures`: name the ways a project's traces go wrong, then mark which traces show
//! them (M34, docs/FAILURE_MODES.md).
//!
//! `propose` reads traces with no list in hand and posts a draft. `tag` applies a frozen list. The
//! model is called directly, like every judge call: never through `lt-gateway`.

mod annotate;
mod ask;
mod group;
mod prompts;
mod propose;
mod reading;
mod saved;
mod select;
mod source;
mod tag;
mod tag_store;
mod taxonomy;
#[cfg(test)]
mod testkit;
#[cfg(test)]
mod tests_group;
#[cfg(test)]
mod tests_propose;
#[cfg(test)]
mod tests_tag;

use std::path::Path;

use anyhow::{bail, Result};
use lighttrack_core::{ModelPriceRow, PriceBook};
use lighttrack_engine::EngineConfig;

use crate::cli::{Cli, FailuresCmd};

/// The price book compiled in, for runs that talk to no API.
const EMBEDDED_PRICING: &str = include_str!("../../../../config/pricing.json");

pub(crate) fn run(
    cli: &Cli,
    http: &reqwest::blocking::Client,
    engine: &EngineConfig,
    action: &FailuresCmd,
) -> Result<()> {
    let state = Path::new(saved::DIR);
    match action {
        FailuresCmd::Propose {
            project,
            name,
            max_traces,
            random_share,
            saturate_after,
            model,
            from_file,
            out,
            plan,
        } => {
            let args = propose::ProposeArgs {
                project,
                name,
                max_traces: *max_traces as usize,
                random_share: *random_share,
                saturate_after: *saturate_after as usize,
                model: model.as_deref().unwrap_or(&cli.model),
                from_file: from_file.as_deref(),
                out: out.as_deref(),
                plan: *plan,
            };
            propose::run(cli, http, engine, state, &args).map(|_| ())
        }
        FailuresCmd::Tag {
            project,
            taxonomy,
            model,
            limit,
            from_file,
            taxonomy_file,
            out,
            plan,
        } => {
            let files = match (from_file, taxonomy_file, out) {
                (Some(f), Some(t), Some(o)) => Some((f.as_str(), t.as_str(), o.as_str())),
                _ => None,
            };
            let args = tag::TagArgs {
                project,
                taxonomy: taxonomy.as_deref(),
                model: model.as_deref().unwrap_or(&cli.model),
                limit: *limit as usize,
                files,
                plan: *plan,
            };
            tag::run(cli, http, engine, state, &args).map(|_| ())
        }
    }
}

/// What models cost: the API's book, or the compiled-in one when the run must not call it.
fn prices(cli: &Cli, http: &reqwest::blocking::Client, offline: bool) -> Vec<ModelPriceRow> {
    if offline {
        PriceBook::from_json_str(EMBEDDED_PRICING)
            .unwrap_or_default()
            .rows()
    } else {
        crate::bench::fetch_prices(cli, http)
    }
}

/// Print what the run would ask and decide whether it may: `false` under `--plan`, an error when
/// the estimate alone is past `--max-cost`.
fn cleared(
    asker: &ask::Asker,
    questions: &[ask::Question],
    then: &str,
    plan: bool,
) -> Result<bool> {
    let (line, over) = asker.preflight(questions, then);
    println!("{line}");
    if plan {
        println!("nothing was asked and nothing was written (--plan)");
        return Ok(false);
    }
    if over {
        bail!("the estimate is past --max-cost: raise it, or ask about fewer traces");
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use testkit::{Rig, TempDir, World};

    #[test]
    fn offline_runs_price_calls_from_the_compiled_in_book_whatever_the_effort() {
        let r = Rig::new("mod-prices", "0", World::new(|_| (200, String::new())));
        let book = prices(&r.cli, &r.http, true);
        assert_eq!(r.with(|w| w.requests.clone()), []);
        let dir = TempDir::new("prices");
        let saved = saved::Saved::load(&dir.0, "x").expect("load");
        let spec = "anthropic/claude-haiku-4-5@low";
        let asker = ask::Asker::new(&r.engine, spec, book, 0.0, saved);
        let (line, _) = asker.preflight(&[prompts::note("t", "hello")], "");
        assert!(line.contains("~$0.0"), "{line}");
    }
}
