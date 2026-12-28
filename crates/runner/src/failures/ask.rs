//! One paid question at a time: saved answers first, then the budget, then the model.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::OnceLock;

use anyhow::Result;
use serde::{de::DeserializeOwned, Serialize};
use serde_json::Value;

use lighttrack_core::{split_effort, ModelPriceRow};
use lighttrack_engine::{
    build_fenced_prompt, parse_judge_spec, run_structured_accounted, EngineConfig, FailureClass,
    Metering, Routing, Spend,
};

use super::saved::{digest, Saved, SavedAnswer};
use crate::budget::Budget;
use crate::rubric::tally::spend_cost;
use crate::util::price_gen_cost_checked;

/// Characters per token, for estimates only.
const CHARS_PER_TOKEN: u64 = 4;
/// Traces in a row without a usable answer after which a run stops: a model that cannot do the task
/// fails every trace, and each failure is two paid calls.
pub(crate) const GIVE_UP_AFTER: usize = 8;
/// Answer tokens an estimate assumes per call.
const EST_OUT: u64 = 250;

/// A question about untrusted material. Anything a trace or a model wrote goes in `blocks`, which
/// are fenced; `instructions` hold only this program's own words.
pub(crate) struct Question {
    /// The trace it is about, empty for a question about the list. Part of the saved answer's key
    /// and never sent: two traces with the same text are two questions, each with its own cost.
    pub(crate) trace_id: String,
    pub(crate) instructions: String,
    pub(crate) blocks: Vec<(&'static str, String)>,
    pub(crate) schema: Value,
}

impl Question {
    fn key(&self, model: &str) -> String {
        let schema = self.schema.to_string();
        let mut parts = vec![
            model,
            self.trace_id.as_str(),
            self.instructions.as_str(),
            schema.as_str(),
        ];
        for (label, content) in &self.blocks {
            parts.extend([*label, content.as_str()]);
        }
        digest(&parts)
    }

    fn chars(&self) -> u64 {
        let blocks: usize = self.blocks.iter().map(|(_, c)| c.len()).sum();
        (self.instructions.len() + blocks) as u64
    }
}

pub(crate) struct Answer<T> {
    pub(crate) value: T,
    /// What the answer cost when it was bought, which may have been an earlier run.
    pub(crate) cost_usd: Option<f64>,
}

#[derive(Debug, Clone)]
pub(crate) enum AskError {
    /// Not asked: the run's `--max-cost` was already reached.
    Halted,
    /// Asked, and no usable answer came back.
    Failed {
        why: String,
        /// Every later call would fail the same way: no credential, a spent seat, a refused model.
        fatal: bool,
    },
}

pub(crate) struct Asker<'a> {
    engine: EngineConfig,
    spec: &'a str,
    provider: String,
    model: String,
    metering: Metering,
    prices: Vec<ModelPriceRow>,
    budget: Budget,
    pub(crate) saved: Saved,
    calls: AtomicU64,
    reused: AtomicU64,
    tokens: AtomicU64,
    unpriced: AtomicBool,
    /// Why every later call would fail, once one has said so: the rest of a batch is not sent.
    dead: OnceLock<String>,
}

impl<'a> Asker<'a> {
    pub(crate) fn new(
        engine: &EngineConfig,
        spec: &'a str,
        prices: Vec<ModelPriceRow>,
        max_cost: f64,
        saved: Saved,
    ) -> Self {
        let (provider, model) = parse_judge_spec(spec);
        Asker {
            engine: engine.clone(),
            spec,
            metering: Routing::of(engine).metering_of(&provider),
            provider,
            model,
            prices,
            budget: Budget::new(max_cost),
            saved,
            calls: AtomicU64::new(0),
            reused: AtomicU64::new(0),
            tokens: AtomicU64::new(0),
            unpriced: AtomicBool::new(false),
            dead: OnceLock::new(),
        }
    }

    pub(crate) fn spec(&self) -> &str {
        self.spec
    }

    pub(crate) fn is_saved(&self, q: &Question) -> bool {
        self.saved.get(&q.key(self.spec)).is_some()
    }

    /// Answer `q`, from disk when this exact question was answered before. `parse` decides what is
    /// usable; an unusable answer gets the engine's one repair re-ask and is then a failure.
    pub(crate) fn ask<T: Serialize + DeserializeOwned>(
        &self,
        q: &Question,
        parse: impl Fn(&Value) -> Result<T, String>,
    ) -> Result<Answer<T>, AskError> {
        let key = q.key(self.spec);
        if let Some(s) = self.saved.get(&key) {
            if let Ok(value) = serde_json::from_value(s.value) {
                self.reused.fetch_add(1, Ordering::Relaxed);
                return Ok(Answer {
                    value,
                    cost_usd: s.cost_usd,
                });
            }
        }
        if let Some(why) = self.dead.get() {
            return Err(AskError::Failed {
                why: why.clone(),
                fatal: true,
            });
        }
        if self.budget.exhausted() {
            self.budget.halt();
            return Err(AskError::Halted);
        }
        let blocks: Vec<(&str, &str)> = q.blocks.iter().map(|(l, c)| (*l, c.as_str())).collect();
        let prompt = build_fenced_prompt(&q.instructions, &blocks);
        self.calls.fetch_add(1, Ordering::Relaxed);
        let answered = run_structured_accounted(
            &self.engine,
            &self.provider,
            &self.model,
            &prompt,
            q.schema.clone(),
            parse,
        );
        let out = match answered {
            Ok(a) => a,
            Err(f) => {
                self.charge(&f.spend);
                let fatal = matches!(
                    f.error.class(),
                    FailureClass::Refused(_) | FailureClass::Exhausted { .. }
                );
                let why = f.to_string();
                if fatal {
                    let _ = self.dead.set(why.clone());
                }
                return Err(AskError::Failed { why, fatal });
            }
        };
        let cost_usd = self.charge(&out.spend);
        if out.injection_suspected {
            eprintln!(
                "  ! some of the text just read imitated a prompt boundary; it was neutralized"
            );
        }
        // The answer is paid for and usable either way, so a full disk loses the resume, not it.
        let value = serde_json::to_value(&out.value).unwrap_or(Value::Null);
        if let Err(e) = self.saved.put(key, SavedAnswer { value, cost_usd }) {
            eprintln!("  ! answer not saved, a resumed run would pay for it again: {e:#}");
        }
        Ok(Answer {
            value: out.value,
            cost_usd,
        })
    }

    /// The model as the price book spells it: effort changes how much is spent, not the rate.
    fn priced_model(&self) -> &str {
        split_effort(&self.model).0
    }

    /// Book what a call cost; `None` when nobody knows its price.
    fn charge(&self, s: &Spend) -> Option<f64> {
        self.tokens.fetch_add(s.tokens(), Ordering::Relaxed);
        let (usd, priced) = spend_cost(s, &self.prices, &self.provider, self.priced_model());
        if !priced {
            self.unpriced.store(true, Ordering::Relaxed);
            return None;
        }
        self.budget.spend(self.metering, usd);
        Some(usd)
    }

    /// What asking `questions` new ones would cost, and whether the model has a price at all.
    fn estimate(&self, questions: &[&Question]) -> (f64, bool) {
        let input = questions.iter().map(|q| q.chars() / CHARS_PER_TOKEN).sum();
        price_gen_cost_checked(
            &self.prices,
            &self.provider,
            self.priced_model(),
            Some(input),
            Some(EST_OUT * questions.len() as u64),
        )
    }

    /// The pre-flight line for the per-trace `questions`, and whether `--max-cost` refuses them.
    pub(crate) fn preflight(&self, questions: &[Question], then: &str) -> (String, bool) {
        let new: Vec<&Question> = questions.iter().filter(|q| !self.is_saved(q)).collect();
        let (usd, priced) = self.estimate(&new);
        let dollars = match (priced, self.metering) {
            (false, _) => format!("no list price for {}, so no estimate", self.spec),
            (true, Metering::Paid) => format!("~${usd:.2}"),
            (true, Metering::Seat) => {
                format!("~${usd:.2} at list price, on a subscription seat, not held to --max-cost")
            }
        };
        let line = format!(
            "plan: {} trace(s) to ask {} about, {} already answered; {dollars}{then}",
            new.len(),
            self.spec,
            questions.len() - new.len(),
        );
        let limit = self.budget.limit_usd().unwrap_or(f64::INFINITY);
        (line, self.metering == Metering::Paid && usd > limit)
    }

    pub(crate) fn halted_message(&self) -> String {
        format!(
            "stopped at --max-cost ${:.2}. Every answer so far is saved in {}; run the same \
             command again to go on without paying for them twice",
            self.budget.limit_usd().unwrap_or(0.0),
            self.saved.path().display()
        )
    }

    pub(crate) fn spend_line(&self) -> String {
        let mut s = format!(
            "spend: ${:.4}, {} question(s) asked, {} answered from disk, {} tokens",
            self.budget.spent_usd(),
            self.calls.load(Ordering::Relaxed),
            self.reused.load(Ordering::Relaxed),
            self.tokens.load(Ordering::Relaxed),
        );
        if self.budget.seat_usd() > 0.0 {
            s.push_str(&format!(
                "; plus ${:.4} at list price on a subscription seat, not billed",
                self.budget.seat_usd()
            ));
        }
        if self.unpriced.load(Ordering::Relaxed) {
            s.push_str(&format!(
                "; {} has no known price, so this is undercounted and --max-cost cannot bind",
                self.spec
            ));
        }
        s
    }
}
