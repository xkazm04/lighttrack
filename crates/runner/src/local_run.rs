//! One answer, generated and scored on this machine without the API: what `lt-runner try` and
//! `lt-runner spec admit` both do, over the dev cases and over one regression case, and what
//! `lt-runner spec fairness` does several times per case.
//!
//! None of them writes a run: a partial run in the benchmark's history would become the "previous
//! comparable run" the CI gate compares against.

use anyhow::{anyhow, Context, Result};
use serde_json::json;

use lighttrack_core::{BenchTarget, BenchmarkCase, ModelPriceRow, PriceBook, Rubric, TokenUsage};
use lighttrack_engine::{parse_judge_spec, run_rubric_judge_accounted, EngineConfig, EngineError};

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

/// One draw of a case. What its calls spent is kept apart per payer, and kept when no verdict came
/// of them: a ceiling that forgot a failed trial's money would not be one.
pub(crate) struct Draw {
    /// The answer and whether it passed.
    pub(crate) scored: std::result::Result<(String, bool), EngineError>,
    pub(crate) generated: Spent,
    pub(crate) judged: Spent,
    /// The error is the target's own, not the judge's.
    pub(crate) generation_failed: bool,
}

/// The book above as rows, for a pre-flight estimate.
pub(crate) fn price_rows() -> Result<Vec<ModelPriceRow>> {
    Ok(book()?.rows())
}

fn book() -> Result<PriceBook> {
    PriceBook::from_json_str(PRICING).map_err(|e| anyhow!("the compiled-in price book: {e}"))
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
        let rubric =
            serde_json::from_value(s.rubric.body(&s.name)).context("building the rubric")?;
        Ok(LocalRun {
            engine,
            judge: parse_judge_spec(s.judge_or(&cli.model)),
            rubric,
            book: book()?,
        })
    }

    /// Ask `t` the case's request once and score the answer with the spec's rubric.
    pub(crate) fn answer(
        &self,
        t: &BenchTarget,
        c: &BenchmarkCase,
    ) -> std::result::Result<Scored, EngineError> {
        let d = self.draw(t, c, true);
        let mut spent = d.generated;
        spent.add(d.judged);
        d.scored.map(|(output, pass)| Scored {
            output,
            pass,
            spent,
        })
    }

    /// [`answer`](Self::answer) with the sampling left open when `pin` is false. Repeated draws of
    /// one case must not be pinned: at temperature 0 they are one draw, counted several times.
    pub(crate) fn draw(&self, t: &BenchTarget, c: &BenchmarkCase, pin: bool) -> Draw {
        let expected = c.expected.as_deref();
        let rt = ResolvedTarget::literal(t.clone());
        let g = match rt.generate(self.engine, &c.input, expected, pin) {
            Ok(g) => g,
            Err(e) => {
                return Draw {
                    scored: Err(e),
                    generated: Spent::default(),
                    judged: Spent::default(),
                    generation_failed: true,
                }
            }
        };
        let generated = self.price(
            g.cost_usd,
            (&t.provider, &t.model),
            g.input_tokens,
            g.output_tokens,
        );
        let (jp, jm) = &self.judge;
        let judged = run_rubric_judge_accounted(
            self.engine,
            jp,
            jm,
            &self.rubric,
            &c.input,
            expected,
            &g.output,
            1,
            1,
        );
        let price = |cost, input, output| self.price(cost, (jp, jm), input, output);
        let (scored, judged) = match judged {
            // An all-deterministic rubric sampled no judge: no call, so nothing unpriced.
            Ok(o) if o.samples == 0 => (Ok((g.output, o.pass)), Spent::default()),
            Ok(o) => (
                Ok((g.output, o.pass)),
                price(o.cost_usd, o.input_tokens, o.output_tokens),
            ),
            Err(f) if f.spend.cost_usd.is_none() && f.spend.tokens() == 0 => {
                (Err(f.error), Spent::default())
            }
            Err(f) => {
                let s = f.spend;
                let spent = price(s.cost_usd, Some(s.input_tokens), Some(s.output_tokens));
                (Err(f.error), spent)
            }
        };
        Draw {
            scored,
            generated,
            judged,
            generation_failed: false,
        }
    }

    /// One call's cost: the provider's own figure, else its tokens at the book's price.
    fn price(
        &self,
        cost: Option<f64>,
        (provider, model): (&str, &str),
        input: Option<u64>,
        output: Option<u64>,
    ) -> Spent {
        let usage = TokenUsage {
            input: input.unwrap_or(0),
            output: output.unwrap_or(0),
            ..Default::default()
        };
        match cost.or_else(|| self.book.cost_usd(provider, model, &usage)) {
            Some(usd) => Spent { usd, unpriced: 0 },
            None => Spent {
                usd: 0.0,
                unpriced: 1,
            },
        }
    }
}
