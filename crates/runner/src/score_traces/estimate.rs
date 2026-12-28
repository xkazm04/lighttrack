//! What a staged cycle is about to call and spend, printed before the first paid call and all that
//! `--plan` does.

use lighttrack_core::ModelPriceRow;
use lighttrack_engine::Metering;

use super::read::Read;
use super::stages::Purse;
use crate::util::price_gen_cost_checked;

/// Characters per token, the usual rule of thumb for English. Dense JSON runs lower, so a trace of
/// mostly tool results costs more than this says.
const CHARS_PER_TOKEN: usize = 4;
/// Instructions around the evidence, and a typical answer, in tokens.
const PROMPT_TOKENS: usize = 400;
const JUDGE_ANSWER_TOKENS: usize = 400;
const SCREEN_ANSWER_TOKENS: usize = 60;

/// One stage's expected calls.
pub(super) struct Expected {
    pub(super) calls: usize,
    pub(super) input_tokens: usize,
    output_tokens: usize,
}

impl Expected {
    pub(super) fn screens<'a>(texts: impl Iterator<Item = &'a Read>) -> Expected {
        let mut e = Expected {
            calls: 0,
            input_tokens: 0,
            output_tokens: 0,
        };
        for t in texts {
            e.calls += 1;
            e.input_tokens += t.screen_text.len() / CHARS_PER_TOKEN + PROMPT_TOKENS;
            e.output_tokens += SCREEN_ANSWER_TOKENS;
        }
        e
    }

    /// `calls` verdicts at the average length of `open`: which traces a screen will admit is not
    /// known before it runs.
    pub(super) fn verdicts<'a>(open: impl Iterator<Item = &'a Read>, calls: usize) -> Expected {
        let lengths: Vec<usize> = open.map(|t| t.input.len() + t.output.len()).collect();
        let mean = lengths.iter().sum::<usize>() / lengths.len().max(1);
        Expected {
            calls,
            input_tokens: calls * (mean / CHARS_PER_TOKEN + PROMPT_TOKENS),
            output_tokens: calls * JUDGE_ANSWER_TOKENS,
        }
    }

    pub(super) fn line(&self, stage: &str, purse: &Purse, prices: &[ModelPriceRow]) -> String {
        let who = format!("{}/{}", purse.provider, purse.model);
        let head = format!(
            "  {stage}: up to {} call(s) to {who}, about {} input tokens",
            self.calls, self.input_tokens
        );
        if self.calls == 0 {
            return format!("  {stage}: no call needed");
        }
        let (usd, priced) = price_gen_cost_checked(
            prices,
            &purse.provider,
            &purse.model,
            Some(self.input_tokens as u64),
            Some(self.output_tokens as u64),
        );
        match (priced, purse.metering) {
            (false, _) => format!("{head}, no price known for this model"),
            (true, Metering::Paid) => format!("{head}, about ${usd:.2}"),
            (true, Metering::Seat) => {
                format!("{head}, about ${usd:.2} at list price, on a subscription seat")
            }
        }
    }
}
