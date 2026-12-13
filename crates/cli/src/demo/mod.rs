//! `lt demo` — replay the bundled issue-triage Lab run into a LightTrack: fetch each issue's text
//! from GitHub, seed the recorded outputs as events with their recorded verdicts and the
//! maintainers' labels, let the server measure the judge's κ, record one benchmark run per target,
//! and print the matrix and the Judge Card.
//!
//! Layout: `pack` (the embedded files), `github` (issue text), `derive` (inputs, predictions,
//! labels), `aggregate`, `bodies` (request bodies), `seed` (the writes), `api`, `report`.
//!
//! Dev/test only: `LIGHTTRACK_DEMO_PACK_DIR=<dir>` replays `<dir>/{case,rubric,recording}.json`
//! instead of the embedded pack.

mod aggregate;
mod api;
mod bodies;
mod cache;
mod derive;
#[cfg(test)]
mod fixture;
mod github;
mod pack;
mod pack_json;
mod report;
mod seed;

use anyhow::{bail, Result};

use crate::cli::{Cli, DemoArgs};
use api::Api;
use pack::{Loaded, Pack};

const START_SERVER: &str =
    "lighttrack-api   (installed beside lt; binds 127.0.0.1:8787, dev mode, SQLite in ./data)";

pub(crate) fn run(cli: &Cli, args: &DemoArgs) -> Result<()> {
    let pack = match pack::load()? {
        Loaded::Ready(p) => p,
        Loaded::Pending(why) => bail!(
            "the recorded run is not bundled in this build ({why}). `lt demo` replays a recorded \
             Lab run; this binary was built before one was exported."
        ),
    };
    let api = Api::new(cli);
    health(&api)?;
    println!(
        "lt demo: {} ({}), recorded {} with LightTrack {} — judge {}",
        pack.case.name,
        pack.case.repo,
        &pack.recording.recorded_at,
        pack.recording.version,
        pack.recording.judge
    );

    let fetched = fetch_issues(&pack, args.github_token.as_deref())?;
    let cells = derive::cells(&pack, &fetched.texts);
    let aggs = aggregate::aggregate(&pack.recording.targets, &cells);

    let project = project_id(args);
    let created = seed::ensure_project(&api, &project)?;
    println!(
        "  project    {project} ({})",
        if created { "created" } else { "exists, reused" }
    );
    let rubric_id = seed::ensure_rubric(&api, &project, &pack.rubric)?;
    let (bench_id, bench_new) = seed::ensure_benchmark(&api, &project, &pack, &rubric_id, &cells)?;
    let mut counts = seed::Counts::default();
    seed::seed_cells(&api, &project, &pack, &rubric_id, &cells, &mut counts)?;
    let judge = pack.recording.judge.as_str();
    let computed = seed::calibrate(&api, &project, judge, &rubric_id);
    let trust = seed::trust(&api, &project, judge, &rubric_id);
    seed::record_runs(
        &api,
        &project,
        &bench_id,
        &pack,
        &rubric_id,
        &aggs,
        &mut counts,
    )?;
    println!(
        "  seeded     rubric {rubric_id}, benchmark {bench_id} ({}), {} events ({} new, {} already \
         there), {} verdicts, {} maintainer labels, {} runs ({} new)",
        if bench_new { "new" } else { "reused" },
        cells.len(),
        counts.events_new,
        counts.events_replayed,
        counts.scores,
        counts.labels,
        counts.runs_new + counts.runs_kept,
        counts.runs_new,
    );

    println!("\n{}", report::matrix(&aggs));
    println!("{}", card(&pack, &rubric_id, &computed, &trust));
    print!(
        "{}",
        report::next_steps(api.base(), &project, judge, &rubric_id, &bench_id)
    );
    Ok(())
}

fn health(api: &Api) -> Result<()> {
    match api.send(reqwest::Method::GET, "/health/live", None) {
        Ok((s, _)) if (200..300).contains(&s) => Ok(()),
        Ok((s, v)) => bail!(
            "the LightTrack API at {} answered /health/live with HTTP {s} ({}). Is --base / \
             LIGHTTRACK_URL pointing at a LightTrack API?",
            api.base(),
            api::reason(&v)
        ),
        Err(e) => bail!(
            "no LightTrack API at {} ({e:#}).\nStart one:  {START_SERVER}\nor point --base / \
             LIGHTTRACK_URL at yours.",
            api.base()
        ),
    }
}

fn fetch_issues(pack: &Pack, token: Option<&str>) -> Result<github::FetchReport> {
    let http = github::client()?;
    let repo = pack.case.repo.as_str();
    let cache_root = cache::root();
    let mut cached = 0usize;
    let rep = github::fetch_all(
        &pack.case.items,
        |it| {
            if let Some(hit) = cache_root.as_deref().and_then(|r| cache::get(r, repo, it)) {
                cached += 1;
                return Ok(hit);
            }
            let got = github::fetch_one(&http, repo, &it.id, token)?;
            if let (
                Some(r),
                github::Fetched::Issue {
                    title,
                    body,
                    updated_at,
                },
            ) = (&cache_root, &got)
            {
                cache::put(r, repo, &it.id, title, body, updated_at);
            }
            Ok(got)
        },
        github::progress,
    )?;
    println!(
        "  issues     {} of {} ready ({cached} from the local cache); skipped {} edited since the \
         recording, {} gone",
        rep.texts.len(),
        rep.total,
        rep.changed,
        rep.missing
    );
    if let Some(n) = rep.rate_limited_after {
        println!(
            "  GitHub rate-limited the fetch after {n} issue(s); the demo continues with those. \
             Set GITHUB_TOKEN (or --github-token) to raise the 60/hour unauthenticated limit."
        );
    }
    if rep.texts.is_empty() {
        bail!("no issue text could be fetched, so there is nothing to seed");
    }
    Ok(rep)
}

/// `--reset` cannot erase in place: the API has no delete for events, scores, labels or
/// calibrations. A reset therefore seeds a fresh project beside the old one, and says so.
fn project_id(args: &DemoArgs) -> String {
    if !args.reset {
        return args.project.clone();
    }
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let fresh = format!("{}-r{secs}", args.project);
    println!(
        "  --reset    the API cannot delete events, scores, labels or calibrations, so '{}' is left \
         as it is and the demo seeds a fresh project '{fresh}'. Archive the old one with: \
         lt projects archive {}",
        args.project, args.project
    );
    fresh
}

fn card(
    pack: &Pack,
    rubric_id: &str,
    computed: &Result<serde_json::Value>,
    trust: &Result<serde_json::Value>,
) -> String {
    let labeler = bodies::labeler(&pack.case.repo);
    report::judge_card(&report::CardInput {
        judge: &pack.recording.judge,
        rubric: pack.rubric_name(),
        rubric_id,
        labeler: &labeler,
        recorded_at: &pack.recording.recorded_at,
        version: &pack.recording.version,
        sha: &pack.recording.sha,
        computed: computed.as_ref().map_err(|e| format!("{e:#}")),
        trust: trust.as_ref().map_err(|e| format!("{e:#}")),
    })
}
