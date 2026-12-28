//! Comparison mode: generate outputs from each target, judge them, compare quality × cost × latency.
//! Records per-dimension breakdown + agreement. With `gen_samples > 1` it generates several
//! candidates per case and averages their scores (generation self-consistency), so a single
//! lucky/unlucky output doesn't dominate — the judge is sampled separately via `samples`.
//!
//! Split by phase: [`cell`] computes one `(target, case)` call, [`acc`] folds a target's cells,
//! [`finish`] decides its verdict, [`report`] posts its run, [`summary`] builds the cross-target
//! matrix summary, and [`run`] sequences them.

mod acc;
mod cell;
mod claim;
mod finish;
pub(crate) mod health;
mod matrix;
mod params;
mod persist;
mod report;
mod row;
mod run;
mod summary;

#[cfg(test)]
mod class_tests;
#[cfg(test)]
mod e2e_tests;
#[cfg(test)]
mod matrix_tests;
#[cfg(test)]
mod render_tests;
#[cfg(test)]
pub(crate) mod stub;

use anyhow::Result;

pub(crate) use params::CompareParams;

use run::{compare_matrix, Outcome};

/// Run a comparison and print its summary; returns the run-level status.
pub(crate) fn run_compare(p: CompareParams) -> Result<String> {
    let done = match compare_matrix(&p)? {
        Outcome::Aborted => return Ok("aborted".to_string()),
        Outcome::Done(d) => d,
    };
    match lighttrack_render::render("compare", &done.summary) {
        Some(md) => println!("\n{md}"),
        None => println!("\n{}", serde_json::to_string_pretty(&done.summary)?),
    }
    // Optional pairwise phase: printed *alongside* (after) the per-target table, never replacing it.
    if p.pairwise {
        crate::pairwise::run_pairwise_matrix(
            p.cli,
            p.http,
            p.engine,
            p.bench,
            p.cases,
            p.targets,
            &done.rubric,
            &done.prices,
            &done.jp,
            &done.jm,
            p.jobs,
        )?;
    }
    Ok(done.status)
}
