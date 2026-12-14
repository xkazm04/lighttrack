use serde_json::Value;

use lighttrack_core::{Benchmark, BenchmarkCase, Difficulty, EndpointIdentity};
use lighttrack_engine::EngineConfig;

use crate::cli::Cli;
use crate::runctl::RunControl;
use crate::targets::ResolvedTarget;

/// Everything `run_compare` takes. This was twelve positional arguments behind an
/// `#[allow(clippy::too_many_arguments)]`, two of them adjacent `u32`s and two adjacent `bool`-ish
/// knobs a caller could transpose without the compiler noticing.
pub(crate) struct CompareParams<'a> {
    pub(crate) cli: &'a Cli,
    pub(crate) http: &'a reqwest::blocking::Client,
    pub(crate) engine: &'a EngineConfig,
    pub(crate) bench: &'a Benchmark,
    pub(crate) cases: &'a [BenchmarkCase],
    pub(crate) targets: &'a [ResolvedTarget],
    pub(crate) samples: u32,
    pub(crate) gen_samples: u32,
    pub(crate) pairwise: bool,
    pub(crate) jobs: usize,
    pub(crate) report_extra: Option<&'a Value>,
    pub(crate) ctl: &'a RunControl<'a>,
    /// Keep each judged answer on its score (`detail.candidate`); off with `--no-store-answers`.
    pub(crate) store_answers: bool,
}

/// The run-level facts every later phase reads, fixed once the matrix has been computed.
pub(super) struct RunCtx<'a> {
    pub(super) p: &'a CompareParams<'a>,
    pub(super) jp: String,
    pub(super) jm: String,
    /// Candidates generated per case (`gen_samples`, floored at one).
    pub(super) ng: u32,
    pub(super) budget: crate::budget::Budget,
    /// Prior runs of this benchmark, for the paired per-case test.
    pub(super) history: Vec<lighttrack_core::BenchmarkRun>,
    pub(super) dsv: Option<u64>,
    /// Targets in the family the corrected α is taken over.
    pub(super) m: usize,
    pub(super) n_c: usize,
    pub(super) cancelled: bool,
    pub(super) case_tiers: Vec<Option<Difficulty>>,
    pub(super) endpoint_identity: Option<EndpointIdentity>,
    pub(super) estimate_usd: f64,
}
