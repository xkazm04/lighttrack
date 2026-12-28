//! The surface-by-surface driver.
//!
//! One rule, applied uniformly: for every [`Surface`] the backend either serves it — in which case
//! its full semantics run — or it does not, in which case every method the surface owns must refuse
//! with [`StoreError::Unsupported`](crate::StoreError::Unsupported). A backend cannot sit between
//! the two, which is what "advisory" capabilities used to mean in practice.

use lighttrack_core::new_id;

use super::{
    admission, alerts, benchmark_matrices, catalog, collective, contributions, dataset_lineage,
    devices, events, failure_modes, forecast, job_leases, job_lifecycle, jobs, judge_forge,
    label_sessions, labels, maintenance, margin, margin_policy, outcome_policies, outcomes,
    pricing, projects, prompts, refusals, relay, revenue, revenue_batch, rollup, rubric_context,
    schedules, scope_family, score_summary, scores, tenancy, trace_tags, traces, use_case_evidence,
    use_cases,
};
use crate::{Result, Store, Surface};

pub(super) fn run(store: &dyn Store) -> Result<()> {
    let caps = store.capabilities();
    // One project for the whole run, as before: the sections that read a rollup depend on the events
    // an earlier section wrote, and `Surface::ALL` is ordered so `EventsCore` lays that foundation
    // first. Everything else is keyed by fresh ids and tolerant of a shared database.
    let pid = new_id();

    for &surface in Surface::ALL {
        if caps.has(surface) {
            section(store, &pid, surface)?;
        } else {
            refusals::assert_all_refuse(store, surface)?;
        }
    }
    // Tenancy cuts across surfaces rather than living in one, so it runs last, over whatever this
    // backend declared: every project-bearing entity type gets the cross-project collision case
    // that used to exist only for traces (M17).
    tenancy::tenancy(store, &caps)?;
    Ok(())
}

/// The full semantics of one declared surface.
fn section(store: &dyn Store, pid: &str, surface: Surface) -> Result<()> {
    match surface {
        Surface::EventsCore => {
            events::events(store, pid)?;
            events::open_provider_identity(store)?;
            projects::projects_keys_limits(store, pid)?;
            scores::scores(store, pid)?;
            catalog::prices(store)?;
            catalog::benchmarks(store, pid)?;
            benchmark_matrices::benchmark_matrices(store, pid)?;
            catalog::datasets(store, pid)?;
            catalog::rubrics(store, pid)?;
            rubric_context::rubric_context(store, pid)?;
            jobs::jobs(store)?;
            admission::admission(store)?;
            admission::admission_batch(store)?;
            admission::admission_race(store)?;
            revenue::revenue(store)?;
            revenue_batch::revenue_batch_is_all_or_nothing(store)?;
        }
        Surface::EventFilters => {
            events::scoped_usage(store)?;
            scope_family::model_family_usage(store)?;
            events::parity_gap_methods(store)?;
        }
        Surface::Rollup => rollup::rollup(store)?,
        Surface::RedactionPosture => events::redaction_posture(store)?,
        Surface::RevenueReprice => revenue::reprice(store)?,
        Surface::ScoreFilters => scores::score_filters(store)?,
        Surface::Traces => traces::traces(store)?,
        Surface::Forecast => forecast::forecast(store)?,
        Surface::MarginBreakdowns => margin::margin(store)?,
        Surface::Prompts => prompts::prompts(store)?,
        Surface::UseCases => {
            use_cases::use_cases(store, pid)?;
            use_case_evidence::use_case_evidence(store, pid)?;
        }
        Surface::Relay => relay::relay(store, pid)?,
        Surface::Collective => collective::collective(store)?,
        Surface::ProjectAdmin => projects::project_admin(store)?,
        Surface::KeyAdmin => projects::key_admin(store, pid)?,
        Surface::LimitLifecycle => projects::limit_lifecycle(store, pid)?,
        Surface::MarginPolicies => margin_policy::margin_policies(store, pid)?,
        Surface::JobLeases => {
            job_leases::job_cancellation(store)?;
            job_leases::job_leases(store)?;
            job_lifecycle::job_lifecycle(store)?;
        }
        Surface::Schedules => schedules::schedules(store, pid)?,
        Surface::Alerts => alerts::alerts(store, pid)?,
        Surface::AlertRouting => alerts::alert_routing(store, pid)?,
        Surface::Maintenance => maintenance::maintenance(store)?,
        Surface::Metrics => maintenance::metrics(store)?,
        Surface::Pricing => pricing::pricing(store)?,
        Surface::Devices => devices::devices(store)?,
        Surface::Contributions => contributions::contributions(store)?,
        Surface::ScoreSummaries => score_summary::score_summaries(store)?,
        Surface::Labels => labels::labels(store, pid)?,
        Surface::Calibrations => labels::calibrations(store, pid)?,
        Surface::DatasetLineage => dataset_lineage::dataset_lineage(store, pid)?,
        Surface::LabelSessions => label_sessions::label_sessions(store, pid)?,
        Surface::JudgeForge => judge_forge::judge_forge(store, pid)?,
        Surface::ToolCalls => super::tool_calls::tool_calls(store, pid)?,
        Surface::Outcomes => {
            outcomes::outcomes(store, pid)?;
            outcome_policies::outcome_policies(store)?
        }
        Surface::FailureModes => {
            failure_modes::failure_taxonomies(store)?;
            trace_tags::trace_tags(store)?
        }
    }
    Ok(())
}
