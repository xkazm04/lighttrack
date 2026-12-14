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
//! [`score`] scores them, [`report`] folds the result and [`persist`] records it — as two
//! benchmark runs under the project's replay benchmark, and nothing else.

mod candidate_arm;
mod persist;
mod report;
mod score;
mod select;
mod served_arm;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_select;
mod window;

use anyhow::{bail, Context, Result};
use chrono::Utc;

use lighttrack_core::{JudgeTrustVerdict, ReplayJudge, ReplayWindow, Rubric};
use lighttrack_engine::{parse_judge_spec, EngineConfig};

use crate::cli::Cli;
use crate::dataset_import::enc;
use crate::judge_spec::Judge;
use crate::util::now_ts;

/// The name a replay is filed under when the window is not narrowed to a use case or route.
const ALL_TRAFFIC: &str = "all";

/// `lt-runner replay`'s flags.
pub(crate) struct ReplayArgs<'a> {
    pub(crate) project: &'a str,
    pub(crate) since: &'a str,
    pub(crate) until: Option<&'a str>,
    pub(crate) name: Option<&'a str>,
    pub(crate) served: Option<&'a str>,
    pub(crate) candidate: &'a str,
    pub(crate) system_prompt_file: Option<&'a str>,
    pub(crate) n: usize,
    pub(crate) strategy: &'a str,
    pub(crate) score_by: &'a str,
    pub(crate) rubric: Option<&'a str>,
    pub(crate) report: Option<&'a str>,
    pub(crate) report_md: Option<&'a str>,
    pub(crate) store_answers: bool,
}

/// A recorded replay.
#[derive(Debug, Clone)]
pub(crate) struct Finished {
    pub(crate) replay_id: String,
    /// `passed` | `regressed` | `no_baseline`.
    pub(crate) status: String,
}

/// Every spelling a stored `scored_by` may carry for this judge: the canonical `provider/model`
/// this runner writes, and the bare model a provider reports back (with and without an effort).
fn judge_names(spec: &str) -> (String, Vec<String>) {
    let (jp, jm) = parse_judge_spec(spec);
    let canonical = format!("{jp}/{jm}");
    let bare = jm.split('@').next().unwrap_or(&jm).to_string();
    let mut names = vec![canonical.clone(), jm, bare];
    names.dedup();
    (canonical, names)
}

/// The judge's standing on this rubric, verbatim from the trust endpoint. A rubric no model
/// judges has no judge to distrust; an unreadable answer is `None`, never a guess.
fn judge_trust(
    cli: &Cli,
    http: &reqwest::blocking::Client,
    project: &str,
    rubric: &Rubric,
    judge: &str,
) -> (Option<String>, Option<String>) {
    if !crate::gate::rubric_is_model_judged(Some(rubric)) {
        return (Some(crate::gate::TRUST_NOT_APPLICABLE.to_string()), None);
    }
    let path = format!(
        "/v1/judges/trust?judge={}&project={}&rubric_id={}",
        enc(judge),
        enc(project),
        enc(&rubric.id)
    );
    match crate::http::get::<JudgeTrustVerdict>(cli, http, &path) {
        Ok(v) => (Some(v.trust.as_str().to_string()), v.label_source),
        Err(e) => {
            eprintln!("  note: could not read the judge's trust ({e:#})");
            (None, None)
        }
    }
}

pub(crate) fn run(
    cli: &Cli,
    http: &reqwest::blocking::Client,
    engine: &EngineConfig,
    args: &ReplayArgs<'_>,
) -> Result<Finished> {
    // Everything that can be refused without spending anything is refused first.
    let strategy = window::Strategy::parse(args.strategy)?;
    let scorer = score::ScoreBy::parse(args.score_by)?.resolve();
    if args.n == 0 {
        bail!("--n must be at least 1");
    }
    let system_override = match args.system_prompt_file {
        Some(f) => Some(
            std::fs::read_to_string(f)
                .with_context(|| format!("reading --system-prompt-file {f}"))?,
        ),
        None => None,
    };
    let candidate = candidate_arm::Candidate::parse(args.candidate, system_override)?;
    let score::Scorer::Judge = scorer;
    let Some(rubric_id) = args.rubric else {
        bail!("a judge-scored replay needs --rubric <id>: the stored rubric both arms are scored under");
    };
    let judge = Judge::resolve(cli, http, None, Some(rubric_id))?;
    let Judge::Structured(rubric) = &judge else {
        bail!("--rubric must name a stored rubric");
    };

    let now = Utc::now();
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
    let name = args.name.unwrap_or(ALL_TRAFFIC);
    println!(
        "replay '{name}': {} sampled of {eligible} eligible ({} in the window) · candidate {}",
        sampled.len(),
        selection.of,
        candidate.label()
    );

    let started_at = now_ts();
    let reg = persist::register(
        cli,
        http,
        args.project,
        name,
        &candidate.label(),
        Some(rubric_id),
    )?;
    let prices = crate::bench::fetch_prices(cli, http);
    let candidates = candidate_arm::generate_all(engine, &candidate, &sampled, &prices, cli.jobs);

    // Scoring dispatches on the resolved scorer; the report names it in `scored_by`.
    let (canonical, names) = judge_names(&engine.model);
    let (scores, judge_block) = match scorer {
        score::Scorer::Judge => {
            let stored =
                served_arm::stored_verdicts(cli, http, args.project, &rubric.id, &names, &sampled);
            let ctx = score::JudgeCtx {
                engine,
                judge: &judge,
                stored: &stored,
            };
            let scores = score::by_judge(&ctx, &sampled, &candidates, cli.jobs);
            let tally = score::tally(&scores);
            let (trust, label_source) = judge_trust(cli, http, args.project, rubric, &canonical);
            let block = ReplayJudge {
                model: canonical.clone(),
                rubric_id: rubric.id.clone(),
                trust,
                label_source,
                calls: tally.calls,
                reused: tally.reused,
                identical: tally.identical,
            };
            (scores, Some(block))
        }
    };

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
        sampled: &sampled,
        candidates: &candidates,
        scores: &scores,
        candidate: &candidate,
        scorer,
        judge: judge_block,
        served_run_id: &reg.served_run_id,
        store_answers: args.store_answers,
    });

    let ctx = persist::ScoreCtx {
        project: args.project,
        rubric_label: judge.label(),
        rubric_id: &rubric.id,
        scored_by: &canonical,
        store_answers: args.store_answers,
    };
    let unrecorded = persist::post_scores(cli, http, &ctx, &reg, &sampled, &candidates, &scores);
    persist::post_runs(
        cli,
        http,
        &reg,
        &built,
        candidate.target(),
        &sampled,
        &candidates,
        &scores,
        &started_at,
    )?;

    let body = report::as_api_body(&built, &reg.replay_id, name);
    let md = lighttrack_render::render("get_replay", &body)
        .unwrap_or_else(|| serde_json::to_string_pretty(&body).unwrap_or_default());
    println!("\n{md}");
    let errors: Vec<&String> = scores.iter().flat_map(|s| &s.errors).collect();
    if !errors.is_empty() {
        eprintln!("{} arm(s) got no verdict (counted as void):", errors.len());
        for e in errors.iter().take(5) {
            eprintln!("  ! {e}");
        }
    }
    if unrecorded > 0 {
        eprintln!("{unrecorded} verdict(s) were not recorded; the run report still carries them.");
    }
    if let Some(path) = args.report {
        std::fs::write(path, serde_json::to_string_pretty(&body)?)
            .with_context(|| format!("writing --report {path}"))?;
    }
    if let Some(path) = args.report_md {
        std::fs::write(path, &md).with_context(|| format!("writing --report-md {path}"))?;
    }
    Ok(Finished {
        replay_id: reg.replay_id,
        status: built.block.status,
    })
}
