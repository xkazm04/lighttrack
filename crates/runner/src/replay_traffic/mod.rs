//! `lt-runner replay` (track residue, M32): recorded traffic re-answered by a candidate.
//!
//! Production already answered these requests; the question a replay asks is how the answers
//! would have changed under a different configuration, measured on the same requests. So there
//! are two arms over one pinned cohort: the **served** arm is the stored output (zero generation
//! calls), the **candidate** arm is one direct engine call per recorded input, and both are scored
//! the same way.
//!
//! Named `replay_traffic` because `replay` already means the idempotent-write rule elsewhere.
//!
//! The steps, each in its own module: [`window`] reads the events, [`select`] sorts them into
//! replayable and refused-by-name, [`candidate_arm`] and [`served_arm`] produce the two answers,
//! [`score`] plans the scorers and [`scoring`] runs them ([`score_outcome`] against the reference
//! an outcome recorded, [`score_judge`] by the rubric judge), [`reading`] and [`report`] fold the
//! result and [`persist`] records it — as two benchmark runs under the project's replay
//! benchmark, and nothing else — and [`emit`] prints it. [`aa`] is the identity branch: the served configuration against
//! itself, whose disagreement every later replay prints as its floor.

mod aa;
mod candidate_arm;
mod command;
mod emit;
mod persist;
mod policy;
mod reading;
mod report;
mod score;
mod score_judge;
mod score_outcome;
mod scoring;
mod select;
mod served_arm;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_lab;
#[cfg(test)]
mod tests_outcome;
#[cfg(test)]
mod tests_select;
#[cfg(test)]
mod tests_side_by_side;
#[cfg(test)]
mod tests_world;
mod window;

use anyhow::{bail, Context, Result};
use lighttrack_core::time::Timestamp;

use lighttrack_core::{ReplayRegistration, ReplayWindow};
use lighttrack_engine::EngineConfig;

pub(crate) use command::{command, job};
pub(crate) use select::user_text;

use crate::budget::Budget;
use crate::cli::Cli;
use crate::judge_spec::Judge;
use crate::util::now_ts;

/// The name a replay is filed under when the window is not narrowed to a use case or route.
const ALL_TRAFFIC: &str = "all";

/// `lt-runner replay`'s flags — and a `replay_run` job's payload, which is the same thing as data.
pub(crate) struct ReplayArgs<'a> {
    pub(crate) project: &'a str,
    pub(crate) since: &'a str,
    pub(crate) until: Option<&'a str>,
    pub(crate) name: Option<&'a str>,
    pub(crate) served: Option<&'a str>,
    /// Required unless `aa`.
    pub(crate) candidate: Option<&'a str>,
    pub(crate) system_prompt_file: Option<&'a str>,
    /// The overriding system prompt as text (a queued replay has no file to read).
    pub(crate) system_prompt: Option<&'a str>,
    pub(crate) n: usize,
    pub(crate) strategy: &'a str,
    pub(crate) score_by: &'a str,
    pub(crate) policy: Option<&'a str>,
    pub(crate) rubric: Option<&'a str>,
    pub(crate) aa: bool,
    /// Ceiling on the candidate arm's generation spend, in US dollars; `<= 0` is none.
    pub(crate) max_cost: f64,
    /// The registration a queued replay was enqueued with; `None` registers here.
    pub(crate) registered: Option<&'a ReplayRegistration>,
    pub(crate) report: Option<&'a str>,
    pub(crate) report_md: Option<&'a str>,
    pub(crate) store_answers: bool,
}

/// A recorded replay.
#[derive(Debug, Clone)]
pub(crate) struct Finished {
    pub(crate) replay_id: String,
    /// `passed` | `regressed` | `no_baseline` | `partial`.
    pub(crate) status: String,
    /// What the verdict was scored by: `outcome_reference` or `judge`.
    pub(crate) scored_by: &'static str,
    /// The judge's standing, as `--gate` reads it: `not_applicable` for an outcome-scored replay,
    /// the trust endpoint's answer for a judge-scored one, `None` when it could not be read.
    pub(crate) trust: Option<String>,
}

fn system_override(args: &ReplayArgs<'_>) -> Result<Option<String>> {
    let text = match (args.system_prompt, args.system_prompt_file) {
        (Some(_), Some(_)) => bail!("give the system prompt as text or as a file, not both"),
        (Some(t), None) => Some(t.to_string()),
        (None, Some(f)) => Some(
            std::fs::read_to_string(f)
                .with_context(|| format!("reading --system-prompt-file {f}"))?,
        ),
        (None, None) => None,
    };
    if args.aa && text.is_some() {
        bail!("--aa replays the served configuration: each request keeps its own system prompt");
    }
    Ok(text)
}

pub(crate) fn run(
    cli: &Cli,
    http: &reqwest::blocking::Client,
    engine: &EngineConfig,
    args: &ReplayArgs<'_>,
) -> Result<Finished> {
    // Everything that can be refused without spending anything is refused first.
    let strategy = window::Strategy::parse(args.strategy)?;
    let asked = score::ScoreBy::parse(args.score_by)?;
    if args.n == 0 {
        bail!("--n must be at least 1");
    }
    let system = system_override(args)?;
    let named = match args.candidate {
        Some(c) => Some(candidate_arm::Candidate::parse(c, system)?),
        None if args.aa => None,
        None => bail!(
            "--candidate is required: the configuration under test (or --aa to replay the served \
             configuration against itself)"
        ),
    };
    let judge = args
        .rubric
        .map(|r| Judge::resolve(cli, http, None, Some(r)))
        .transpose()?;
    let judge = match &judge {
        Some(j @ Judge::Structured(rubric)) => Some((j, rubric.as_ref())),
        Some(_) => bail!("--rubric must name a stored rubric"),
        None => None,
    };

    let now = Timestamp::now();
    let win = window::Window {
        project: args.project.to_string(),
        since: window::resolve_instant(args.since, now)?,
        until: args
            .until
            .map(|u| window::resolve_instant(u, now))
            .transpose()?,
        name: args.name.map(str::to_string),
        served: args.served.map(str::to_string),
    };
    let events = window::fetch_window(cli, http, &win)?;
    let selection = select::select(&events);
    if selection.eligible.is_empty() {
        // Exit 1 with the reason named. An empty replay that "passed" would be the worst answer
        // this command could give.
        return Err(selection.nothing_eligible());
    }
    let eligible = selection.eligible.len() as u32;
    let sampled = window::sample(selection.eligible, args.n, strategy);
    let candidate = match named {
        Some(c) => c,
        None => candidate_arm::Candidate::parse(&aa::served_spec(&sampled)?, None)?,
    };
    if args.aa {
        aa::check(&candidate, &sampled)?;
    }

    // Which scorers can read this cohort is settled before the candidate is asked anything: a
    // replay nothing can score must not spend on generation first.
    let policy = policy::resolve_policy(cli, http, args.project, args.policy)?;
    let anchors = policy
        .as_ref()
        .map(|p| score_outcome::anchors(cli, http, args.project, p, &sampled, cli.jobs));
    let plan = score::plan(
        asked,
        score::Available {
            policy: policy.is_some(),
            covered: anchors.as_deref().map_or(0, score_outcome::covered),
            sampled: sampled.len(),
            rubric: judge.is_some(),
        },
    )?;
    let name = args.name.unwrap_or(ALL_TRAFFIC);
    println!(
        "replay '{name}': {} sampled of {eligible} eligible ({} in the window) · candidate {} · \
         scored by {}{}",
        sampled.len(),
        selection.of,
        candidate.label(),
        plan.verdict.as_str(),
        if args.aa { " · A/A" } else { "" }
    );

    let started_at = now_ts();
    let reg = match args.registered {
        Some(r) => persist::Registered::from(r),
        None => persist::register(
            cli,
            http,
            args.project,
            name,
            &candidate.label(),
            judge.map(|(_, r)| r.id.as_str()),
        )?,
    };
    let aa_floor = if args.aa {
        None
    } else {
        aa::floor(cli, http, args.project, name, &sampled, plan.verdict)
    };
    let prices = crate::bench::fetch_prices(cli, http);
    let budget = Budget::new(args.max_cost);
    let candidates =
        candidate_arm::generate_all(engine, &candidate, &sampled, &prices, cli.jobs, &budget);
    let cohort = score::Cohort {
        sampled: &sampled,
        candidates: &candidates,
    };

    let scorers = scoring::Scorers {
        cli,
        http,
        engine,
        project: args.project,
        judge,
        outcome: policy.as_ref().zip(anchors.as_deref()),
    };
    let verdict = scorers.run(plan.verdict, &cohort)?;
    // The other scorer's reading, beside the verdict and never part of it.
    let also = match plan.also {
        Some(other) => {
            let s = scorers.run(other, &cohort)?;
            let reading = reading::read(&cohort, &s.scores, &candidate, s.scorer);
            Some(reading.into_also(s.scorer, s.policy, s.judge))
        }
        None => None,
    };

    let trust = verdict.trust();
    let built = report::build(report::Inputs {
        window: ReplayWindow {
            since: win.since.clone(),
            until: win.until.clone(),
            name: args.name.map(str::to_string),
            sampled: 0,
            eligible,
            of: selection.of,
            ineligible: selection.ineligible,
            scrubbed: 0,
            strategy: strategy.as_str().to_string(),
        },
        cohort,
        scores: &verdict.scores,
        candidate: &candidate,
        scorer: verdict.scorer,
        policy: verdict.policy.clone(),
        judge: verdict.judge.clone(),
        also,
        replay_id: &reg.replay_id,
        served_run_id: &reg.served_run_id,
        aa: args.aa,
        aa_floor,
        halted: budget.halted(),
        store_answers: args.store_answers,
    });

    let scores = &verdict.scores;
    let ctx = persist::ScoreCtx {
        project: args.project,
        rubric_label: &verdict.rubric_label,
        rubric_id: verdict.rubric_id.as_deref(),
        scored_by: &verdict.scored_by,
        store_answers: args.store_answers,
    };
    let unrecorded = persist::post_scores(cli, http, &ctx, &reg, &sampled, &candidates, scores);
    persist::post_runs(
        cli,
        http,
        &reg,
        &built,
        candidate.target(),
        &sampled,
        &candidates,
        scores,
        &started_at,
    )?;

    emit::emit(&emit::Emit {
        built: &built,
        replay_id: &reg.replay_id,
        name,
        scores,
        budget: &budget,
        unrecorded,
        report: args.report,
        report_md: args.report_md,
    })?;
    Ok(Finished {
        replay_id: reg.replay_id,
        status: built.block.status,
        scored_by: verdict.scorer.as_str(),
        trust,
    })
}
