//! The rule vocabulary — what a limit measures, over which rolling window, at what threshold, with
//! which reaction — and the pure evaluation of one rule against a current value.

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};

use super::{CostEvidence, Escalation, LimitScope, LimitStatus, Threshold, ThresholdBasis};

/// What a limit measures over its window.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum LimitMetric {
    #[default]
    CostUsd,
    Calls,
    Tokens,
}

/// Rolling window a limit is evaluated over.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "lowercase")]
pub enum LimitWindow {
    Hour,
    #[default]
    Day,
    Month,
}

impl LimitWindow {
    /// Every window, so a wire parser can derive its accepted set from the enum rather than
    /// hand-maintaining a parallel string list that drifts when a variant is added (the same
    /// authority shape as `Status::ALL`).
    pub const ALL: [LimitWindow; 3] = [LimitWindow::Hour, LimitWindow::Day, LimitWindow::Month];

    /// The wire/storage literal (`hour` | `day` | `month`) — what serde writes.
    pub fn as_str(&self) -> &'static str {
        match self {
            LimitWindow::Hour => "hour",
            LimitWindow::Day => "day",
            LimitWindow::Month => "month",
        }
    }

    /// Parse a wire literal back to a [`LimitWindow`], or `None` outside the vocabulary.
    pub fn from_wire(s: &str) -> Option<LimitWindow> {
        LimitWindow::ALL.into_iter().find(|w| w.as_str() == s)
    }

    /// How long a client should wait before retrying an ingest a **hard** cap turned away. Nothing
    /// frees capacity until usage ages out of the rolling window, so polling faster than this is
    /// pure waste; it is deliberately far shorter than the window itself, because usage leaves the
    /// window continuously rather than all at once. Advisory — the server does not enforce it.
    pub fn retry_after_secs(&self) -> u64 {
        match self {
            LimitWindow::Hour => 30,
            LimitWindow::Day => 300,
            LimitWindow::Month => 900,
        }
    }

    /// Rolling look-back duration for this window (Month is treated as 30 days for now).
    pub fn lookback(&self) -> Duration {
        match self {
            LimitWindow::Hour => Duration::hours(1),
            LimitWindow::Day => Duration::days(1),
            LimitWindow::Month => Duration::days(30),
        }
    }

    /// The start of the rolling window relative to `now`.
    pub fn since(&self, now: DateTime<Utc>) -> DateTime<Utc> {
        now - self.lookback()
    }
}

/// What happens as a limit is approached and breached. Three genuinely distinct tiers:
///
/// - **`Alert`** — observe-only. Notifies; never rejects anything.
/// - **`Throttle`** — *graduated*. Below [`LimitRule::throttle_start`] nothing happens. Between that
///   ratio and the threshold a proportionally growing share of ingest is shed (HTTP 429 with a short
///   `Retry-After`), so a client feels back-pressure and slows down *before* the wall instead of
///   going from fully accepted to fully rejected between two consecutive events. At and above the
///   threshold it is a hard stop, identical to `Block`.
/// - **`Block`** — an unambiguous hard stop at the threshold, with no shedding beforehand. A strict
///   cap stays strict.
///
/// Both enforcing tiers reject at ingest admission (the event is not recorded). Pre-call refusal —
/// stopping the provider call before a token is bought — is the SDKs' pre-spend admission
/// (`gate()` in the Rust/Python/TS clients), decided from the last ingest response's proximity
/// signal; it mirrors these tiers, it does not replace them.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "lowercase")]
pub enum LimitAction {
    #[default]
    Alert,
    Throttle,
    Block,
}

impl LimitAction {
    /// Whether breaching a rule with this action rejects ingest (HTTP 429). `Alert` is
    /// observe-only (notify but never block); `Throttle` and `Block` both enforce, so a
    /// configured cap actually caps.
    pub fn enforces(self) -> bool {
        matches!(self, LimitAction::Throttle | LimitAction::Block)
    }

    /// Whether this action sheds traffic *before* the threshold. Only `Throttle` does — that is what
    /// makes it a different tier from `Block` rather than a synonym for it.
    pub fn sheds(self) -> bool {
        matches!(self, LimitAction::Throttle)
    }

    /// Strictness order: `Alert` < `Throttle` < `Block`.
    pub fn rank(self) -> u8 {
        match self {
            LimitAction::Alert => 0,
            LimitAction::Throttle => 1,
            LimitAction::Block => 2,
        }
    }

    /// Whether `to` is strictly stricter than `self` — the only direction an escalation may move.
    pub fn is_tightened_by(self, to: LimitAction) -> bool {
        to.rank() > self.rank()
    }
}

/// Ratio at which a `Throttle` rule starts shedding when it sets no [`LimitRule::warn_at`]. Chosen
/// to coincide with the default "you're approaching the cap" intuition: the last fifth of the budget
/// is the ramp.
pub const DEFAULT_THROTTLE_START: f64 = 0.8;

/// A per-project limit. Tripped by **monitored traffic only** — the scoring engine is exempt.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct LimitRule {
    pub id: String,
    pub project_id: String,
    pub metric: LimitMetric,
    pub window: LimitWindow,
    /// The number usage is compared against — a constant, or a share of recognized revenue that is
    /// resolved at evaluation time (see [`Threshold`]). Untagged, so a stored bare number still
    /// deserializes to `Fixed` with byte-identical behaviour.
    pub threshold: Threshold,
    /// The rule's **configured** reaction. While an escalation is live this is shadowed by
    /// [`Escalation::to`] rather than overwritten, so de-escalation is a field clear and never a
    /// remembered undo — see [`LimitRule::effective_action`].
    pub action: LimitAction,
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// Optional soft-warning tier: a fraction of the threshold in `(0, 1)`. When rolling usage
    /// reaches `ratio >= warn_at` *without* breaching, a distinct `limit_warning` alert fires (its
    /// own cooldown) so the operator hears about an approaching cap before the 429. `None` = no
    /// pre-warning (old rules deserialize to this, unchanged). Never enforces.
    #[serde(default)]
    pub warn_at: Option<f64>,
    /// Optional dimension this rule caps (provider / model / use-case). `None` (serde-default) =
    /// project-wide, byte-identical to pre-scope behavior. A scoped rule only counts and rejects
    /// traffic matching its scope.
    #[serde(default)]
    pub scope: Option<LimitScope>,
    /// Optional forecast-driven tightening: when the budget ETA drops under
    /// [`Escalation::on_eta_days`], the sweep stamps [`LimitRule::escalated_until`] and this rule
    /// acts as [`Escalation::to`] until it lapses. `None` (serde-default) = the pre-escalation
    /// behaviour, unchanged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub escalation: Option<Escalation>,
    /// When a live escalation lapses. Set by the sweep, cleared by the sweep's reverse pass, and
    /// self-expiring so a sweep that stops running cannot leave a project throttled forever.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub escalated_until: Option<DateTime<Utc>>,
    /// What created this rule, when it was not a human: `margin_policy:<policy id>:<subject>`. The
    /// policy engine only ever touches rules carrying its own origin, which is what keeps an
    /// operator's hand-made cap safe from automation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
    /// When a policy-created rule stops applying. Past it the rule is inert (and the sweep deletes
    /// it), so a guardrail raised by automation cannot outlive the condition that raised it even if
    /// the sweep is turned off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<DateTime<Utc>>,
}

/// A live escalation, disclosed beside the status it changes (`LimitStatus.action` alone shows only
/// the action in force).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct EscalationDisclosure {
    pub rule_id: String,
    pub configured_action: LimitAction,
    pub escalated_action: LimitAction,
    pub until: DateTime<Utc>,
}

impl EscalationDisclosure {
    /// One clause for a 429 / alert message.
    pub fn describe(&self) -> String {
        format!(
            "escalated from {:?} to {:?} until {}",
            self.configured_action,
            self.escalated_action,
            self.until
                .to_rfc3339_opts(chrono::SecondsFormat::Nanos, true)
        )
    }
}

fn default_true() -> bool {
    true
}

impl LimitRule {
    /// Validate a rule's numeric fields before it is created or updated. A `threshold` of `0`,
    /// negative, or non-finite (`NaN`/`inf`) is nonsensical — the old code silently accepted it and
    /// evaluated `ratio = ∞`, so the cap breached on *any* usage. Callers surface the `Err` as HTTP
    /// 400. Kept pure (and here, beside the type) so create and update share exactly one rule.
    pub fn validate(&self) -> Result<(), String> {
        self.threshold.validate()?;
        if let Some(e) = &self.escalation {
            e.validate()?;
            // A "tightening" that loosens would silently stop a Block rule enforcing the moment the
            // sweep fired it; refuse it where a typo is a 400.
            if !self.action.is_tightened_by(e.to) {
                return Err(format!(
                    "escalation.to ({:?}) must be stricter than the rule's action ({:?}): an \
                     escalation only tightens (alert < throttle < block)",
                    e.to, self.action
                ));
            }
        }
        if let Some(w) = self.warn_at {
            if !(w.is_finite() && w > 0.0 && w < 1.0) {
                return Err(format!(
                    "warn_at must be a fraction strictly between 0 and 1 (got {w})"
                ));
            }
        }
        // A scope with a blank value matches no event, ever: the rule reads as configured on every
        // surface and caps nothing. Refuse it here, where a typo is a 400 and not a silent hole.
        if let Some(s) = &self.scope {
            if s.value().trim().is_empty() {
                return Err(format!(
                    "scope `{}` needs a non-empty value (a blank scope matches no traffic)",
                    s.kind_str()
                ));
            }
        }
        Ok(())
    }

    /// The usage ratio at which a `Throttle` rule begins shedding: its [`LimitRule::warn_at`] when
    /// set (the operator already told us where "approaching" starts — reusing it avoids a second
    /// knob that could contradict the first), else [`DEFAULT_THROTTLE_START`]. Meaningless for the
    /// other actions.
    pub fn throttle_start(&self) -> f64 {
        self.warn_at
            .filter(|w| w.is_finite() && *w > 0.0 && *w < 1.0)
            .unwrap_or(DEFAULT_THROTTLE_START)
    }

    /// Pure evaluation: given the project's current value for this rule's metric+window,
    /// decide whether the limit is breached. The caller computes `current` from the store.
    pub fn evaluate(&self, current: f64) -> LimitStatus {
        self.evaluate_with_evidence(current, None)
    }

    /// The action in force right now: the configured one, or [`Escalation::to`] while an escalation
    /// is live. Reading it (rather than mutating `action`) is what makes escalation reversible.
    pub fn effective_action(&self) -> LimitAction {
        self.effective_action_at(Utc::now())
    }

    pub fn effective_action_at(&self, now: DateTime<Utc>) -> LimitAction {
        match (self.escalation, self.escalated_until) {
            // Re-checked at apply time, not only in `validate`: a rule stored before the tightening
            // rule existed must not have its enforcement loosened by a live escalation.
            (Some(e), Some(until)) if until > now && self.action.is_tightened_by(e.to) => e.to,
            _ => self.action,
        }
    }

    /// What an operator needs to read an escalated rule honestly: the configured action, the action
    /// in force, and when it lapses. `None` when no escalation is live at `now`.
    pub fn escalation_disclosure(&self, now: DateTime<Utc>) -> Option<EscalationDisclosure> {
        let until = self.escalated_until.filter(|u| *u > now)?;
        let escalated = self.escalation?;
        let in_force = self.effective_action_at(now);
        (in_force != self.action).then_some(EscalationDisclosure {
            rule_id: self.id.clone(),
            configured_action: self.action,
            escalated_action: escalated.to,
            until,
        })
    }

    /// Whether this rule counts at all right now: enabled, and not past a policy-set expiry. An
    /// expired rule is inert rather than deleted-on-read — the sweep removes it, so a store with no
    /// sweep running still stops enforcing on time.
    pub fn is_active_at(&self, now: DateTime<Utc>) -> bool {
        self.enabled && self.expires_at.is_none_or(|e| e > now)
    }

    /// The constant a forecast can project against. `+inf` for a revenue-share rule, whose threshold
    /// is only knowable at evaluation time — a forecast against `+inf` yields no ETA, which is the
    /// honest answer rather than a projection against a number we made up.
    pub fn nominal_threshold(&self) -> f64 {
        self.threshold.fixed().unwrap_or(f64::INFINITY)
    }

    /// [`LimitRule::evaluate`] carrying the cost provenance of `current` (see [`CostEvidence`]). The
    /// store passes `Some(..)` for `cost_usd` rules so an operator — and the enforcement decision —
    /// can tell a cap breached on measured spend from one resting on imputation, and so a cap with no
    /// priceable evidence at all rejects instead of reading as a comfortable `$0.00`.
    pub fn evaluate_with_evidence(
        &self,
        current: f64,
        cost_evidence: Option<CostEvidence>,
    ) -> LimitStatus {
        let (threshold, basis) = self.threshold.resolve(None);
        self.evaluate_resolved(current, threshold, basis, cost_evidence)
    }

    /// [`LimitRule::evaluate_with_evidence`] against an **already-resolved** threshold and the basis
    /// that explains it. The admission path and the status surface both resolve a revenue-share rule
    /// against the store before calling this, so the number they enforce on and the number they
    /// report are provably the same one.
    pub fn evaluate_resolved(
        &self,
        current: f64,
        threshold: f64,
        basis: ThresholdBasis,
        cost_evidence: Option<CostEvidence>,
    ) -> LimitStatus {
        self.evaluate_resolved_at(current, threshold, basis, cost_evidence, Utc::now())
    }

    /// [`LimitRule::evaluate_resolved`] at a caller-supplied clock instant. Admission/status callers
    /// use this after computing window bounds and threshold resolution from the same `now`, so an
    /// escalation cannot lapse between the read and the action decision.
    pub fn evaluate_resolved_at(
        &self,
        current: f64,
        threshold: f64,
        basis: ThresholdBasis,
        cost_evidence: Option<CostEvidence>,
        now: DateTime<Utc>,
    ) -> LimitStatus {
        let action = self.effective_action_at(now);
        let ratio = if threshold > 0.0 {
            current / threshold
        } else {
            f64::INFINITY
        };
        let breached = current >= threshold;
        // Warning tier: approaching the cap (ratio past warn_at) but not yet breached. A breached
        // rule is never "warning" — it has already crossed into enforcement/breach alerting.
        let warning = !breached && self.warn_at.is_some_and(|w| ratio >= w);
        // Graduated throttling: linear from `throttle_start` (0% shed) to the threshold (100%). At
        // the threshold and beyond the rule is breached and shedding is moot — reported as 1.0 so the
        // signal is continuous rather than snapping back to zero. `Block` and `Alert` never shed.
        let shed_fraction = if !action.sheds() {
            0.0
        } else if breached {
            1.0
        } else {
            let start = self.throttle_start();
            ((ratio - start) / (1.0 - start)).clamp(0.0, 1.0)
        };
        LimitStatus {
            rule_id: self.id.clone(),
            project_id: self.project_id.clone(),
            metric: self.metric,
            window: self.window,
            action,
            current,
            threshold,
            breached,
            ratio,
            warn_at: self.warn_at,
            warning,
            scope: self.scope.clone(),
            basis,
            cost_evidence,
            shed_fraction,
            shedding: false, // set by the admission path, which knows the candidate event
        }
    }
}
