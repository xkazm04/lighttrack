//! `lt demo` — replay the bundled issue-triage Lab run into a LightTrack: fetch each issue's text
//! from GitHub, seed the recorded outputs as events with their recorded verdicts and the
//! maintainers' labels, let the server measure the judge's κ, record one benchmark run per target,
//! and print the matrix and the Judge Card. A recording that compares several judges over the same
//! answers (schema /2) seeds each judge's verdicts under its own rubric and gets one card per judge.
//!
//! Layout: `pack_files` (the embedded files), `pack` / `pack_json` / `pack_judges` (parsing),
//! `github` (issue text), `derive` (inputs, predictions, labels), `aggregate`, `bodies` /
//! `bodies_judge` (request bodies), `seed` (the writes), `api`, `report`, `card` / `compare`.
//!
//! Dev/test only: `LIGHTTRACK_DEMO_PACK_DIR=<dir>` replays `<dir>/{case,rubric,recording}.json`
//! (and the judge files a /2 recording names, by the same relative paths) instead of the embedded
//! pack.

mod aggregate;
mod api;
mod bodies;
mod bodies_judge;
mod cache;
mod card;
mod compare;
mod derive;
#[cfg(test)]
mod fixture;
#[cfg(test)]
mod fixture_v2;
mod github;
mod pack;
mod pack_files;
mod pack_json;
mod pack_judges;
mod report;
mod seed;

use anyhow::{bail, Result};

use crate::cli::{Cli, DemoArgs};
use api::Api;
use pack::{Loaded, Pack};

const START_SERVER: &str =
    "lighttrack-api   (installed beside lt; binds 127.0.0.1:8787, dev mode, SQLite in ./data)";

pub(crate) fn run(cli: &Cli, args: &DemoArgs) -> Result<()> {
    let pack = match pack_files::load()? {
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
    let primary = pack.judges.first();
    let mut judges = Vec::new();
    // A judge marked `judge_card: false` set the matrix's pass rates but is not one of the judges
    // being measured (Lab #2: its prompt showed half of the label). It is not calibrated either: the
    // viewer would lead with the trust it did not earn.
    if primary.is_none_or(|j| j.card) {
        judges.push(card::JudgeResult {
            judge,
            label: primary
                .filter(|_| pack.multi_judge())
                .map(|j| j.label.as_str()),
            rubric: pack.rubric_name(),
            computed: seed::calibrate(&api, &project, judge, &rubric_id),
            trust: seed::trust(&api, &project, judge, &rubric_id),
            rubric_id: rubric_id.clone(),
            repeatability: primary.and_then(|j| j.repeatability.as_ref()),
        });
    }
    for j in pack.judges.iter().skip(1) {
        let rid = seed::seed_judge(&api, &project, &pack, j, &cells, &mut counts)?;
        judges.push(card::JudgeResult {
            judge: &j.judge,
            label: Some(&j.label),
            rubric: j.rubric_name(),
            computed: seed::calibrate(&api, &project, &j.judge, &rid),
            trust: seed::trust(&api, &project, &j.judge, &rid),
            rubric_id: rid,
            repeatability: j.repeatability.as_ref(),
        });
    }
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
    if pack.multi_judge() {
        println!(
            "             + {} verdicts by {} more judge(s) over the same answers, each under its own \
             rubric",
            counts.judge_scores,
            pack.judges.len() - 1
        );
    }

    println!("\n{}", report::matrix(&aggs));
    println!("{}", card::cards(&pack, &judges));
    let shown: Vec<report::ShownJudge> = judges
        .iter()
        .map(|j| report::ShownJudge {
            label: j.label,
            judge: j.judge,
            rubric_id: &j.rubric_id,
        })
        .collect();
    print!(
        "{}",
        report::next_steps(api.base(), &project, judge, &shown, &bench_id)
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
    let mut rep = github::fetch_all(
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
        for it in pack
            .case
            .items
            .iter()
            .filter(|it| rep.unfetched.contains(&it.id))
        {
            let hit = cache_root.as_deref().and_then(|r| cache::get(r, repo, it));
            let text = match hit {
                Some(github::Fetched::Issue { title, body, .. }) => {
                    github::IssueText { title, body }
                }
                _ => github::IssueText::link(repo, &it.id),
            };
            rep.texts.insert(it.id.clone(), text);
        }
        println!(
            "  GitHub rate-limited the fetch after {n} issue(s). The other {} keep their recorded \
             answers, verdicts and labels, so every number below is complete; they show a link in \
             place of the issue text. For the text: set GITHUB_TOKEN (or --github-token) and rerun \
             with --reset.",
            rep.unfetched.len()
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
