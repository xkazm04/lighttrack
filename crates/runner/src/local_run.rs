//! One answer, generated and scored on this machine without the API: what `lt-runner try` and
//! `lt-runner spec admit` both do, over the dev cases and over one regression case.
//!
//! Neither writes a run: a partial run in the benchmark's history would become the "previous
//! comparable run" the CI gate compares against.

use anyhow::{anyhow, Context, Result};
use serde_json::json;

use lighttrack_core::{BenchTarget, BenchmarkCase, PriceBook, Rubric, TokenUsage};
use lighttrack_engine::{parse_judge_spec, run_rubric_judge, EngineConfig, EngineError};

use crate::cli::Cli;
use crate::spec::ResolvedSpec;
use crate::targets::{refuse_tool_targets, ResolvedTarget};

/// Nothing here calls the API, so a generation the provider did not price is priced by its tokens
/// from the book the source tree ships (the API's own compiled-in fallback).
const PRICING: &str = include_str!("../../../config/pricing.json");

pub(crate) struct LocalRun<'a> {
    engine: &'a EngineConfig,
    judge: (String, String),
    rubric: Rubric,
    book: PriceBook,
}

/// One scored answer, and what it cost.
pub(crate) struct Scored {
    pub(crate) output: String,
    pub(crate) pass: bool,
    pub(crate) spent: Spent,
}

/// Dollars spent, and calls nobody could price.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Spent {
    pub(crate) usd: f64,
    pub(crate) unpriced: usize,
}

impl Spent {
    pub(crate) fn add(&mut self, other: Spent) {
        self.usd += other.usd;
        self.unpriced += other.unpriced;
    }

    /// `{"api_usd", "unpriced_calls"?}`.
    pub(crate) fn json(&self) -> serde_json::Value {
        let mut v = json!({ "api_usd": (self.usd * 1e6).round() / 1e6 });
        if self.unpriced > 0 {
            v["unpriced_calls"] = json!(self.unpriced);
        }
        v
    }
}

impl<'a> LocalRun<'a> {
    /// For the `targets` about to be asked. One that cannot take its tools here is refused now: an
    /// attempt in which every case errored would still be written to the ledger and spend the budget.
    pub(crate) fn new<'t>(
        cli: &Cli,
        engine: &'a EngineConfig,
        s: &ResolvedSpec,
        targets: impl Iterator<Item = &'t BenchTarget>,
    ) -> Result<Self> {
        refuse_tool_targets(targets)?;
        let rubric = serde_json::from_value(json!({
            "name": s.rubric.name.clone().unwrap_or_else(|| s.name.clone()),
            "threshold": s.rubric.threshold,
            "dimensions": s.rubric.dimensions,
        }))
        .context("building the rubric")?;
        let book = PriceBook::from_json_str(PRICING)
            .map_err(|e| anyhow!("the compiled-in price book: {e}"))?;
        Ok(LocalRun {
            engine,
            judge: parse_judge_spec(s.judge_or(&cli.model)),
            rubric,
            book,
        })
    }

    /// Ask `t` the case's request once and score the answer with the spec's rubric.
    pub(crate) fn answer(
        &self,
        t: &BenchTarget,
        c: &BenchmarkCase,
    ) -> std::result::Result<Scored, EngineError> {
        let expected = c.expected.as_deref();
        let rt = ResolvedTarget::literal(t.clone());
        let g = rt.generate(self.engine, &c.input, expected, true)?;
        let (jp, jm) = &self.judge;
        let o = run_rubric_judge(
            self.engine,
            jp,
            jm,
            &self.rubric,
            &c.input,
            expected,
            &g.output,
            1,
            1,
        )?;
        // An all-deterministic rubric sampled no judge: no call, so nothing unpriced.
        let judged = (o.samples > 0).then_some(o.cost_usd);
        let usage = TokenUsage {
            input: g.input_tokens.unwrap_or(0),
            output: g.output_tokens.unwrap_or(0),
            ..Default::default()
        };
        let generated = g
            .cost_usd
            .or_else(|| self.book.cost_usd(&t.provider, &t.model, &usage));
        let mut spent = Spent::default();
        for call in [Some(generated), judged].into_iter().flatten() {
            match call {
                Some(usd) => spent.usd += usd,
                None => spent.unpriced += 1,
            }
        }
        Ok(Scored {
            output: g.output,
            pass: o.pass,
            spent,
        })
    }
}
