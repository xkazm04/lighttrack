//! `lt-runner` — the LightTrack scoring/benchmark worker. Runs locally / on the e2-micro (where
//! `claude` is authenticated and provider keys live), keeping the API free of model invocation.
//!
//! Subcommands: `score` / `score-text` (judge events or ad-hoc pairs), `bench` (run a benchmark:
//! compare / rubric / simple), `dataset build` (sample + anonymize), `serve` (job-queue worker).
//!
//! Since M7 the queue carries all five workloads, not just benchmark runs: `serve` declares which
//! kinds it can run (`--kinds`) and dispatches through `dispatch`, and the daemon subcommands take
//! `--via-queue` to route one cycle through the queue instead of running it in-process. Recurrence
//! is no longer a `--interval` flag or a sweep in this binary — it is a stored `Schedule` the API
//! sweeps, so it exists in deployments that never run a companion worker.
//!
//! Layout: `cli` (args), `http` (API client), `util` (helpers), `judge_spec` (the `--rubric` /
//! `--rubric-id` contract), `score`, `dataset`, `bench` (+`compare`, `rubric`), `serve`.

mod admission;
mod admit;
mod agent_target;
mod answers;
mod batch;
mod bench;
mod bench_cmd;
mod billing;
mod budget;
mod calibrate;
mod calibrate_baseline;
mod calibrate_batch;
mod calibrate_items;
mod calibrate_judge;
mod calibrate_repeat;
mod calibrate_report;
mod calibrate_set;
mod calibrate_watch;
mod calibration_post;
mod case_spend;
mod case_subset;
#[cfg(test)]
mod case_subset_tests;
mod cli;
mod compare;
mod cycle;
mod dataset;
mod dataset_import;
mod dispatch;
mod enqueue;
mod failures;
mod gate;
mod gate_outcome;
#[cfg(test)]
mod gate_spec_blind_tests;
mod gen_report;
mod history;
mod http;
mod judge_forge;
mod judge_spec;
mod labels;
mod ledger;
mod local_run;
mod mine;
mod mutate;
mod pairwise;
mod plan;
mod provenance;
mod regression;
mod replay_traffic;
mod report;
mod rubric;
mod runctl;
mod sandbox;
mod schedule;
mod score;
mod score_traces;
mod serve;
mod serve_api;
mod serve_job;
#[cfg(test)]
mod simple_tests;
mod spec;
mod spec_check;
mod stats;
mod targets;
mod try_cmd;
mod util;

use anyhow::Result;
use clap::Parser;

use cli::{BillingCmd, Cli, Cmd, DatasetCmd};
use lighttrack_core::JobKind;
use lighttrack_engine::EngineConfig;
use serde_json::{json, Map, Value};

/// Stack for the thread the command runs on. The dispatch below is one function over every
/// subcommand's arguments, and an unoptimised build gives each arm its own slots: its frame is
/// larger than the 1 MiB a Windows main thread gets, so a debug `lt-runner` overflowed its stack
/// before parsing `--version`. A thread's stack is the one size the process chooses for itself.
const COMMAND_STACK_BYTES: usize = 32 * 1024 * 1024;

fn main() -> Result<()> {
    let command = std::thread::Builder::new()
        .name("lt-runner".into())
        .stack_size(COMMAND_STACK_BYTES)
        .spawn(run)?;
    match command.join() {
        Ok(result) => result,
        Err(panic) => std::panic::resume_unwind(panic),
    }
}

fn run() -> Result<()> {
    let _ = dotenvy::dotenv(); // load .env (GEMINI_API_KEY, OPENAI_API_KEY, LIGHTTRACK_*) if present
    let cli = Cli::parse();
    let engine = EngineConfig {
        claude_bin: lighttrack_engine::resolve_claude_bin(&cli.claude_bin),
        model: cli.model.clone(),
        bare: cli.bare,
        sandbox: sandbox::from_cli(&cli),
    };
    // One probe, before any command runs, because both runners fail in ways that would otherwise
    // repeat per case: Docker's CLI is installed while its daemon is not running, and `contree auth`
    // is the only subcommand that reads NEBIUS_API_KEY / NEBIUS_AI_PROJECT from the environment
    // (`contree run` reads the saved profile), so a keyed .env looks configured and is not.
    if let Some(s) = &engine.sandbox {
        s.preflight()?;
    }
    let http = http::client()?;

    match &cli.cmd {
        Cmd::Score {
            rubric,
            rubric_id,
            project,
            prompt_tag,
            limit,
            interval,
            via_queue,
        } => {
            if *via_queue {
                let mut p = Map::new();
                enqueue::judge_fields(&mut p, rubric.as_deref(), rubric_id.as_deref())?;
                p.insert("limit".into(), json!(limit));
                if let Some(pr) = project {
                    p.insert("project".into(), json!(pr));
                }
                if let Some(t) = prompt_tag {
                    p.insert("prompt_tag".into(), json!(t));
                }
                return enqueue::run_via_queue(
                    &cli,
                    &http,
                    &engine,
                    JobKind::ScoreEvents,
                    Value::Object(p),
                );
            }
            // Resolved once, before any judging: a bad rubric id fails immediately instead of on
            // every tick of an `--interval` loop.
            let judge =
                judge_spec::Judge::resolve(&cli, &http, rubric.as_deref(), rubric_id.as_deref())?;
            score::score_recent(
                &cli,
                &http,
                &engine,
                &judge,
                project.as_deref(),
                prompt_tag.as_deref(),
                *limit,
                *interval,
                cli.jobs,
            )
        }
        Cmd::ScoreText {
            rubric,
            rubric_id,
            input,
            output,
            project,
        } => {
            let judge =
                judge_spec::Judge::resolve(&cli, &http, rubric.as_deref(), rubric_id.as_deref())?;
            score::score_text(&cli, &http, &engine, &judge, input, output, project)
        }
        Cmd::ScoreTraces {
            project,
            rubric,
            rubric_id,
            sample_every,
            errors_always,
            settle_secs,
            limit,
            judge,
            interval,
            once,
            via_queue,
        } => {
            if *via_queue {
                let mut p = Map::new();
                enqueue::judge_fields(&mut p, rubric.as_deref(), rubric_id.as_deref())?;
                p.insert("project".into(), json!(project));
                p.insert("sample_every".into(), json!(sample_every));
                p.insert("errors_always".into(), json!(errors_always));
                p.insert("settle_secs".into(), json!(settle_secs));
                p.insert("limit".into(), json!(limit));
                if let Some(j) = judge {
                    p.insert("judge_model".into(), json!(j));
                }
                return enqueue::run_via_queue(
                    &cli,
                    &http,
                    &engine,
                    JobKind::ScoreTraces,
                    Value::Object(p),
                );
            }
            // Per-command judge override, else the global --model. Built without cloning EngineConfig.
            let eng = EngineConfig {
                claude_bin: engine.claude_bin.clone(),
                model: judge.clone().unwrap_or_else(|| engine.model.clone()),
                bare: engine.bare,
                // The judge model is overridden; the run's sandbox is not.
                sandbox: engine.sandbox.clone(),
            };
            let params = score_traces::Params {
                project,
                rubric_text: rubric.as_deref(),
                rubric_id: rubric_id.as_deref(),
                sample_every: *sample_every,
                errors_always: *errors_always,
                settle_secs: *settle_secs,
                limit: *limit,
                interval: *interval,
                once: *once,
                jobs: cli.jobs,
            };
            score_traces::run(&cli, &http, &eng, &params)
        }
        Cmd::Bench {
            benchmark,
            spec,
            samples,
            gen_samples,
            batch,
            heal,
            gate,
            pairwise,
            baseline,
            write_baseline,
            report,
            report_md,
            project,
            no_store_answers,
            plan,
            cases,
        } => {
            let args = bench_cmd::BenchArgs {
                benchmark: benchmark.as_deref(),
                spec: spec.as_deref(),
                samples: *samples,
                gen_samples: *gen_samples,
                batch: *batch,
                heal: *heal,
                gate: *gate,
                pairwise: *pairwise,
                baseline: baseline.as_deref(),
                write_baseline: write_baseline.as_deref(),
                report: report.as_deref(),
                report_md: report_md.as_deref(),
                project: project.as_deref(),
                store_answers: !*no_store_answers,
                cases: cases.as_deref(),
            };
            let code = if *plan {
                plan::run(&cli, &http, &args)?
            } else {
                bench_cmd::run(&cli, &http, &engine, &args)?
            };
            if code != 0 {
                std::process::exit(code);
            }
            Ok(())
        }
        Cmd::Labels { action } => match action {
            cli::LabelsCmd::Import {
                file,
                project,
                labeler,
            } => labels::import(&cli, &http, file, project.as_deref(), labeler.as_deref()),
        },
        Cmd::Dataset { action } => match action {
            DatasetCmd::Build {
                project,
                name,
                n,
                llm_scrub,
                strategy,
                from,
                below,
                dedupe,
            } => {
                let spec = dataset::spec_from_flags(strategy, from, *below, *dedupe, *n)?;
                // The client-side path stays the default for a plain `recent` build and is the ONLY
                // path that can add the LLM scrub, which is a paid model call the server does not
                // make. Anything else is a query the server has to run (M24).
                if *llm_scrub || dataset::is_plain_recent(&spec) {
                    dataset::build_dataset(&cli, &http, &engine, project, name, *n, *llm_scrub)
                } else {
                    dataset_import::run_import(&cli, &http, project, name, &spec, true).map(|_| ())
                }
            }
            DatasetCmd::Import {
                project,
                name,
                n,
                strategy,
                from,
                below,
                dedupe,
                freeze,
            } => {
                let spec = dataset::spec_from_flags(strategy, from, *below, *dedupe, *n)?;
                dataset_import::run_import(&cli, &http, project, name, &spec, *freeze).map(|_| ())
            }
            DatasetCmd::Versions { project, name } => {
                dataset::print_versions(&cli, &http, project, name)
            }
            DatasetCmd::Fork { id } => dataset::fork(&cli, &http, id),
        },
        Cmd::Billing { action } => match action {
            BillingCmd::Sync {
                provider,
                project,
                days,
            } => billing::sync(&cli, &http, provider, project, *days),
        },
        Cmd::Schedule {
            project,
            interval,
            once,
            n,
            name_prefix,
            llm_scrub,
            via_queue,
        } => {
            if *via_queue {
                return enqueue::run_via_queue(
                    &cli,
                    &http,
                    &engine,
                    JobKind::DatasetSample,
                    json!({ "project": project, "n": n, "name_prefix": name_prefix,
                            "llm_scrub": llm_scrub }),
                );
            }
            schedule::schedule(
                &cli,
                &http,
                &engine,
                project,
                *interval,
                *once,
                *n,
                name_prefix,
                *llm_scrub,
            )
        }
        Cmd::Serve {
            once,
            interval,
            stale_secs,
            lease_renew_secs,
            kinds,
            providers,
        } => {
            // An unknown kind is refused here rather than silently narrowing the worker to the ones
            // spelled correctly — which would look, from the outside, exactly like an empty queue.
            for k in kinds {
                if JobKind::from_wire(k).is_none() {
                    anyhow::bail!(
                        "unknown --kinds value '{k}': expected {}",
                        JobKind::vocabulary()
                    );
                }
            }
            let params = serve::ServeParams {
                once: *once,
                interval: *interval,
                stale_secs: *stale_secs,
                lease_renew_secs: *lease_renew_secs,
                kinds: kinds.clone(),
                providers: if providers.is_empty() {
                    serve::providers_from_env()
                } else {
                    providers.clone()
                },
            };
            serve::serve(&cli, &http, &engine, &params)
        }
        Cmd::JudgeForge {
            split,
            judge,
            project,
            samples,
        } => judge_forge::run(
            &cli,
            &http,
            &engine,
            &judge_forge::ForgeArgs {
                split,
                judge,
                project: project.as_deref(),
                samples: *samples,
            },
        ),
        Cmd::Calibrate {
            file,
            dataset,
            rubric,
            rubric_id,
            threshold,
            kappa_bar,
            samples,
            repeat,
            compare_batch,
            report,
            watch,
            once,
            interval,
            drift_threshold,
            project,
            via_queue,
        } => {
            calibrate_repeat::refuse_incompatible(
                *repeat,
                *samples,
                *compare_batch,
                *watch || *once,
                *via_queue,
            )?;
            if *via_queue {
                let mut p = Map::new();
                enqueue::judge_fields(&mut p, rubric.as_deref(), rubric_id.as_deref())?;
                if let Some(f) = file {
                    p.insert("file".into(), json!(f));
                }
                if let Some(d) = dataset {
                    p.insert("dataset_id".into(), json!(d));
                }
                p.insert("threshold".into(), json!(threshold));
                p.insert("kappa_bar".into(), json!(kappa_bar));
                p.insert("drift_threshold".into(), json!(drift_threshold));
                p.insert("samples".into(), json!(samples));
                if let Some(pr) = project {
                    p.insert("project".into(), json!(pr));
                }
                return enqueue::run_via_queue(
                    &cli,
                    &http,
                    &engine,
                    JobKind::Calibrate,
                    Value::Object(p),
                );
            }
            let set = calibrate::load_set(&cli, &http, file.as_deref(), dataset.as_deref())?;
            if *watch || *once {
                let params = calibrate_watch::WatchParams {
                    set: &set,
                    rubric_text: rubric.as_deref(),
                    rubric_id: rubric_id.as_deref(),
                    project: project.as_deref(),
                    threshold: *threshold,
                    kappa_bar: *kappa_bar,
                    drift_threshold: *drift_threshold,
                    samples: *samples,
                    interval: *interval,
                    once: *once,
                    jobs: cli.jobs,
                };
                let code = calibrate_watch::watch(&cli, &http, &engine, &params)?;
                if code != 0 {
                    std::process::exit(code);
                }
                Ok(())
            } else if let Some(batch) = *compare_batch {
                let rid = rubric_id.as_deref().ok_or_else(|| {
                    anyhow::anyhow!("--compare-batch needs --rubric-id: batching is only implemented for structured rubrics")
                })?;
                let rubric = calibrate::resolve_rubric(&cli, &http, Some(rid))?
                    .ok_or_else(|| anyhow::anyhow!("rubric {rid} not found"))?;
                let items = set.items.clone();
                let prices = bench::fetch_prices(&cli, &http);
                let (jp, jm) = lighttrack_engine::parse_judge_spec(&cli.model);
                calibrate_batch::compare(
                    &engine, &jp, &jm, &rubric, &items, batch, *samples, cli.jobs, *threshold,
                    &prices,
                )?;
                Ok(())
            } else {
                calibrate::calibrate(
                    &cli,
                    &http,
                    &engine,
                    &set,
                    rubric.as_deref(),
                    rubric_id.as_deref(),
                    *threshold,
                    *kappa_bar,
                    *samples,
                    *repeat,
                    report.as_deref(),
                    cli.jobs,
                )
            }
        }
        // Track residue (M32): appended as one block.
        Cmd::Spec { action } => match action {
            cli::SpecCmd::Propose {
                benchmark,
                spec,
                runs,
                from,
                threshold,
                out,
                md,
            } => mine::propose(
                &cli,
                &http,
                &mine::ProposeArgs {
                    benchmark: benchmark.as_deref(),
                    spec: spec.as_deref(),
                    runs: *runs,
                    from,
                    threshold: *threshold,
                    out: out.as_deref(),
                    md: md.as_deref(),
                },
            ),
            cli::SpecCmd::Apply {
                proposal,
                spec,
                inline,
            } => mine::apply(
                &cli,
                &http,
                &mine::ApplyArgs {
                    proposal,
                    spec,
                    inline: *inline,
                },
            ),
            cli::SpecCmd::Explain {
                case,
                benchmark,
                runs,
                proposal,
            } => mine::explain(
                &cli,
                &http,
                &mine::ExplainArgs {
                    case,
                    benchmark,
                    runs: *runs,
                    proposal: proposal.as_deref(),
                },
            ),
            cli::SpecCmd::Check {
                spec,
                from_run,
                ledger,
                report,
            } => {
                let (ledger, report) = (ledger.as_deref(), report.as_deref());
                let code = spec_check::run(&cli, &http, spec, from_run, ledger, report)?;
                if code != 0 {
                    std::process::exit(code);
                }
                Ok(())
            }
            cli::SpecCmd::Admit {
                spec,
                case,
                before,
                target,
                samples,
                ledger,
            } => {
                let args = admit::AdmitArgs {
                    spec,
                    case,
                    before,
                    target: target.as_deref(),
                    samples: *samples,
                    ledger: ledger.as_deref(),
                };
                let code = admit::run(&cli, &engine, &args)?;
                if code != 0 {
                    std::process::exit(code);
                }
                Ok(())
            }
            cli::SpecCmd::Fairness {
                spec,
                target,
                reference,
                trials,
                target_band,
                reference_min,
                case,
                from_trials,
                report,
                plan,
            } => {
                let args = spec::fairness::FairnessArgs {
                    spec: spec.as_deref(),
                    target: target.as_deref(),
                    reference: reference.as_deref(),
                    from_trials: from_trials.as_deref(),
                    band: lighttrack_core::FairnessBand {
                        target_min: target_band.0,
                        target_max: target_band.1,
                        reference_min: *reference_min,
                        trials: *trials,
                    },
                    cases: case,
                    report: report.as_deref(),
                    plan: *plan,
                };
                let code = spec::fairness::run(&cli, &http, &engine, &args)?;
                if code != 0 {
                    std::process::exit(code);
                }
                Ok(())
            }
        },
        Cmd::Try {
            spec,
            target,
            json,
            ledger,
        } => {
            let args = try_cmd::TryArgs {
                spec,
                target: target.as_deref(),
                json: *json,
                ledger: ledger.as_deref(),
            };
            try_cmd::run(&cli, &engine, &args).map(|_| ())
        }
        Cmd::Replay {
            project,
            since,
            until,
            name,
            served,
            candidate,
            system_prompt_file,
            n,
            strategy,
            score_by,
            rubric,
            report,
            report_md,
            no_store_answers,
            policy,
            aa,
            gate,
        } => {
            let args = replay_traffic::ReplayArgs {
                project,
                since,
                until: until.as_deref(),
                name: name.as_deref(),
                served: served.as_deref(),
                candidate: candidate.as_deref(),
                system_prompt_file: system_prompt_file.as_deref(),
                system_prompt: None,
                n: *n,
                strategy,
                score_by,
                policy: policy.as_deref(),
                rubric: rubric.as_deref(),
                aa: *aa,
                max_cost: cli.max_cost,
                registered: None,
                report: report.as_deref(),
                report_md: report_md.as_deref(),
                store_answers: !*no_store_answers,
            };
            let code = replay_traffic::command(&cli, &http, &engine, &args, *gate)?;
            if code != 0 {
                std::process::exit(code);
            }
            Ok(())
        }
        // Whole-trace judging and failure modes (M34).
        Cmd::Failures { action } => failures::run(&cli, &http, &engine, action),
    }
}
