//! What a staged cycle spent and decided, stage by stage, and the one ceiling both stages share.

use std::sync::Mutex;

use lighttrack_core::{AdmittedBy, ModelPriceRow};
use lighttrack_engine::{parse_judge_spec, EngineConfig, Metering, Routing, Spend};
use serde_json::{json, Value};

use crate::budget::Budget;
use crate::rubric::tally::spend_cost;

/// One stage's calls and what they cost.
#[derive(Debug, Clone, Default)]
pub(super) struct Tally {
    pub(super) calls: usize,
    /// Calls not made because `--max-cost` was reached.
    pub(super) skipped: usize,
    pub(super) paid_usd: f64,
    /// List price of calls a subscription seat answered. Nobody was billed for it.
    pub(super) seat_usd: f64,
    pub(super) tokens: u64,
    pub(super) unpriced: bool,
}

/// A stage's access to money: what its model costs, how it is billed, and the shared ceiling.
pub(super) struct Purse<'a> {
    budget: &'a Budget,
    prices: &'a [ModelPriceRow],
    pub(super) metering: Metering,
    pub(super) provider: String,
    pub(super) model: String,
    tally: Mutex<Tally>,
}

impl<'a> Purse<'a> {
    pub(super) fn new(
        budget: &'a Budget,
        prices: &'a [ModelPriceRow],
        engine: &EngineConfig,
    ) -> Purse<'a> {
        let (provider, model) = parse_judge_spec(&engine.model);
        Purse {
            budget,
            prices,
            metering: Routing::of(engine).metering_of(&provider),
            provider,
            model,
            tally: Mutex::default(),
        }
    }

    /// Whether one more call may be made. Asked before each call, so calls already in flight when
    /// the ceiling is reached still finish; a refusal is counted.
    pub(super) fn open(&self) -> bool {
        if !self.budget.exhausted() {
            return true;
        }
        self.budget.halt();
        self.with(|t| t.skipped += 1);
        false
    }

    /// Record one call; returns what it cost, or `None` when no price is known.
    pub(super) fn pay(&self, s: &Spend) -> Option<f64> {
        let (usd, priced) = spend_cost(s, self.prices, &self.provider, &self.model);
        self.budget.spend(self.metering, usd);
        self.with(|t| {
            t.calls += 1;
            t.tokens += s.tokens();
            t.unpriced |= !priced;
            match self.metering {
                Metering::Paid => t.paid_usd += usd,
                Metering::Seat => t.seat_usd += usd,
            }
        });
        priced.then_some(usd)
    }

    pub(super) fn tally(&self) -> Tally {
        self.with(|t| t.clone())
    }

    fn with<T>(&self, f: impl FnOnce(&mut Tally) -> T) -> T {
        // A panicked worker leaves plain counters behind, still worth reading.
        f(&mut self.tally.lock().unwrap_or_else(|e| e.into_inner()))
    }
}

impl Tally {
    fn line(&self) -> String {
        if self.calls == 0 {
            return "$0 (no model call)".into();
        }
        let mut s = format!("${:.4}", self.paid_usd);
        if self.seat_usd > 0.0 {
            s.push_str(&format!(
                " billed, ${:.4} at list price on a subscription seat",
                self.seat_usd
            ));
        }
        s.push_str(&format!(" ({} calls, {} tokens)", self.calls, self.tokens));
        if self.unpriced {
            s.push_str(", undercounted: no price for this model");
        }
        s
    }

    fn to_json(&self) -> Value {
        json!({
            "calls": self.calls, "skipped_at_max_cost": self.skipped, "cost_usd": self.paid_usd,
            "seat_list_usd": self.seat_usd, "tokens": self.tokens, "priced": !self.unpriced,
        })
    }
}

/// The screening half of a cycle.
#[derive(Debug, Clone, Default)]
pub(crate) struct ScreenReport {
    pub(super) screener: String,
    /// Looked at in this cycle.
    pub(super) fresh: usize,
    /// Already looked at over the same evidence, and not looked at again.
    pub(super) reused: usize,
    pub(super) failed: usize,
    pub(super) budget: Option<usize>,
    pub(super) admitted: Vec<AdmittedBy>,
    pub(super) spend: Tally,
}

/// What a staged cycle did beside the counts every scorer reports.
#[derive(Debug, Clone, Default)]
pub(crate) struct StageReport {
    pub(super) read: usize,
    /// Traces that stored nothing the judge could read: not judged, and not clean either.
    pub(super) no_text: usize,
    /// Already covered by a verdict that still holds.
    pub(super) covered: usize,
    /// Judged traces whose text was cut to fit.
    pub(super) shortened: usize,
    pub(super) screen: Option<ScreenReport>,
    pub(super) judge: Tally,
}

impl StageReport {
    /// True when screening was tried and not one trace got a suspicion.
    pub(super) fn screened_nothing(&self) -> bool {
        self.screen
            .as_ref()
            .is_some_and(|s| s.failed > 0 && s.fresh + s.reused == 0)
    }

    pub(super) fn lines(&self) -> Vec<String> {
        let mut out = vec![format!(
            "  traces: {} read, {} with no stored text to read, {} already judged",
            self.read, self.no_text, self.covered
        )];
        if self.read > 0 && self.no_text == self.read {
            out.push(
                "  none of these traces stored any text, so nothing about them was judged. Record \
                 input and output on the application's calls, or check the project's redaction."
                    .into(),
            );
        }
        if let Some(s) = &self.screen {
            out.push(format!(
                "  screen {}: {} looked at, {} already screened, {} failed; spent {}",
                s.screener,
                s.fresh,
                s.reused,
                s.failed,
                s.spend.line()
            ));
            let of = |by| s.admitted.iter().filter(|x| **x == by).count();
            out.push(format!(
                "  admitted {}{}: {} random, {} error, {} by suspicion",
                s.admitted.len(),
                s.budget
                    .map_or(String::new(), |b| format!(" of at most {b}")),
                of(AdmittedBy::Random),
                of(AdmittedBy::Error),
                of(AdmittedBy::Suspicion)
            ));
        }
        out.push(format!(
            "  judge: spent {}{}",
            self.judge.line(),
            if self.shortened > 0 {
                format!("; {} trace(s) shortened to fit", self.shortened)
            } else {
                String::new()
            }
        ));
        let skipped = self.judge.skipped + self.screen.as_ref().map_or(0, |s| s.spend.skipped);
        if skipped > 0 {
            out.push(format!(
                "  PARTIAL: --max-cost was reached, {skipped} call(s) were not made"
            ));
        }
        out
    }

    pub(crate) fn to_json(&self) -> Value {
        let mut v = json!({
            "read": self.read, "no_text": self.no_text, "already_judged": self.covered,
            "shortened": self.shortened, "judge": self.judge.to_json(),
        });
        if let Some(s) = &self.screen {
            let of = |by| s.admitted.iter().filter(|x| **x == by).count();
            v["screen"] = json!({
                "screener": s.screener, "screened": s.fresh, "reused": s.reused,
                "failed": s.failed, "budget": s.budget,
                "admitted": { "random": of(AdmittedBy::Random), "error": of(AdmittedBy::Error),
                    "suspicion": of(AdmittedBy::Suspicion) },
                "spend": s.spend.to_json(),
            });
        }
        v
    }
}
