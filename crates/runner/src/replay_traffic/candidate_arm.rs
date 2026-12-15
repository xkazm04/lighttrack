//! The candidate arm: the configuration under test, asked each recorded request again.
//!
//! One engine call per sampled input, **direct through `lighttrack-engine`** — never through
//! `lt-gateway`, which would apply the application's admission policy and record the call as the
//! application's own traffic. Nothing here writes an event: a candidate's answers exist only on
//! the replay's scores, so a replay cannot move traffic counts, limits or outcome pairing.

use anyhow::{bail, Result};

use lighttrack_core::replay_fold::sha256_hex;
use lighttrack_core::{BenchTarget, ModelPriceRow, TargetKind};
use lighttrack_engine::{parse_judge_spec, EngineConfig, Routing};

use super::select::Replayable;
use crate::budget::{metering_of_target, Budget};
use crate::targets::ResolvedTarget;
use crate::util::{cost_or_book, parallel_map};

/// The configuration under test.
#[derive(Debug, Clone)]
pub(crate) struct Candidate {
    target: BenchTarget,
    /// `--system-prompt-file`: one prompt for every request, replacing each request's own.
    system_override: Option<String>,
}

impl Candidate {
    /// `provider/model[@effort]`, or an `http(s)://` endpoint that answers like an `http` target.
    pub(crate) fn parse(spec: &str, system_override: Option<String>) -> Result<Candidate> {
        let spec = spec.trim();
        if spec.is_empty() {
            bail!("--candidate is required: provider/model[@effort], or an http(s) target URL");
        }
        let http = spec.starts_with("http://") || spec.starts_with("https://");
        let (provider, model, kind) = if http {
            let kind = TargetKind::Http {
                url: spec.to_string(),
            };
            ("http".to_string(), spec.to_string(), kind)
        } else {
            let (provider, model) = parse_judge_spec(spec);
            (provider, model, TargetKind::Model)
        };
        Ok(Candidate {
            target: BenchTarget {
                provider,
                model,
                system_prompt: None,
                // An endpoint has no provider/model of its own: its url names it.
                label: http.then(|| spec.to_string()),
                prompt_ref: None,
                effort: None,
                kind,
                limits: None,
                schema: None,
                tools: None,
            },
            system_override,
        })
    }

    /// How the candidate is named in the report: the spec it was given as.
    pub(crate) fn label(&self) -> String {
        self.target.display_label()
    }

    /// The target as a run report records it.
    pub(crate) fn target(&self) -> &BenchTarget {
        &self.target
    }

    pub(crate) fn system_prompt_sha256(&self) -> Option<String> {
        self.system_override
            .as_deref()
            .map(|s| sha256_hex(s.as_bytes()))
    }

    /// The system prompt this request is replayed under: the override, else its own.
    fn system_for<'a>(&'a self, ev: &'a Replayable) -> Option<&'a str> {
        self.system_override.as_deref().or(ev.system.as_deref())
    }

    /// What identifies the input the candidate actually saw — with an override in force, two
    /// requests that differed only in their own system prompt are the same input.
    pub(crate) fn input_sha256(&self, ev: &Replayable) -> String {
        let system = self.system_for(ev).unwrap_or("");
        sha256_hex(format!("{system}\u{0}{}", ev.user).as_bytes())
    }

    fn target_for(&self, ev: &Replayable) -> ResolvedTarget {
        let mut target = self.target.clone();
        target.system_prompt = self.system_for(ev).map(str::to_string);
        ResolvedTarget::literal(target)
    }
}

/// One candidate answer and what it cost.
#[derive(Debug, Clone)]
pub(crate) struct Generated {
    pub(crate) answer: String,
    pub(crate) cost_usd: f64,
    pub(crate) latency_ms: Option<u64>,
    pub(crate) tokens: u64,
}

/// Why a request the cost ceiling stopped has no candidate answer.
pub(crate) const NOT_ASKED: &str = "not asked: the replay's cost ceiling was reached";

/// Ask the candidate every sampled request, at most `jobs` at a time. Results are in `sampled`
/// order; a failed call is `Err(reason)` and that request has no candidate verdict — a `void`
/// transition, never a failing score.
///
/// `budget` is the ceiling on what this arm may spend generating. It is checked before each call
/// and never mid-call, so the arm can overshoot by at most the `jobs` calls already in flight; a
/// request it stops is [`NOT_ASKED`] and the budget is marked halted, which is what makes the
/// replay `partial`.
pub(crate) fn generate_all(
    engine: &EngineConfig,
    candidate: &Candidate,
    sampled: &[Replayable],
    prices: &[ModelPriceRow],
    jobs: usize,
    budget: &Budget,
) -> Vec<std::result::Result<Generated, String>> {
    // A seat-answered candidate is recorded at list price beside the paid ledger, never in it:
    // the ceiling binds paid dollars (D35), as it does for a compare run.
    let metering = metering_of_target(Routing::of(engine), &candidate.target);
    parallel_map(sampled.len(), jobs, |i| {
        if budget.exhausted() {
            budget.halt();
            return Err(NOT_ASKED.to_string());
        }
        let ev = &sampled[i];
        let rt = candidate.target_for(ev);
        // `pin`: one answer per request, so ask for the most repeatable one the provider offers.
        let out = rt
            .generate(engine, &ev.user, None, true)
            .map_err(|e| e.to_string())?;
        let (cost_usd, _priced) = cost_or_book(
            out.cost_usd,
            prices,
            &candidate.target.provider,
            candidate.target.bare_model(),
            out.input_tokens,
            out.output_tokens,
        );
        budget.spend(metering, cost_usd);
        Ok(Generated {
            tokens: out.input_tokens.unwrap_or(0) + out.output_tokens.unwrap_or(0),
            answer: out.output,
            cost_usd,
            latency_ms: out.latency_ms,
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use lighttrack_core::time::Timestamp;

    fn ev(system: Option<&str>) -> Replayable {
        Replayable {
            event_id: "e1".into(),
            trace_id: None,
            ts: Timestamp::now(),
            system: system.map(str::to_string),
            user: "hello".into(),
            served_output: "hi".into(),
            served_target: "claude/opus".into(),
            scrubbed: false,
        }
    }

    #[test]
    fn a_candidate_is_a_model_spec_or_an_endpoint() {
        let c = Candidate::parse("claude/sonnet@low", None).unwrap();
        assert_eq!(c.label(), "claude/sonnet@low");
        assert!(c.target.kind.is_model());
        assert_eq!(c.target.model_spec(), "sonnet@low");
        let h = Candidate::parse("http://127.0.0.1:9/t", None).unwrap();
        assert_eq!(h.target.http_url(), Some("http://127.0.0.1:9/t"));
        assert_eq!(h.label(), "http://127.0.0.1:9/t");
        assert!(Candidate::parse("  ", None).is_err());
    }

    /// The request's own system prompt travels with it unless one prompt was put over all of them.
    #[test]
    fn the_events_own_system_prompt_is_used_unless_overridden() {
        let own = Candidate::parse("claude/sonnet", None).unwrap();
        assert_eq!(
            own.target_for(&ev(Some("be brief")))
                .target
                .system_prompt
                .as_deref(),
            Some("be brief")
        );
        assert_eq!(own.target_for(&ev(None)).target.system_prompt, None);
        assert_eq!(own.system_prompt_sha256(), None);
        assert_eq!(own.input_sha256(&ev(Some("a"))).len(), 64);

        let over = Candidate::parse("claude/sonnet", Some("be thorough".into())).unwrap();
        assert_eq!(
            over.target_for(&ev(Some("be brief")))
                .target
                .system_prompt
                .as_deref(),
            Some("be thorough")
        );
        assert_eq!(over.system_prompt_sha256().map(|h| h.len()), Some(64));
        // Under an override the two requests are one input.
        assert_eq!(
            over.input_sha256(&ev(Some("a"))),
            over.input_sha256(&ev(None))
        );
        assert_ne!(
            own.input_sha256(&ev(Some("a"))),
            own.input_sha256(&ev(None))
        );
    }
}
