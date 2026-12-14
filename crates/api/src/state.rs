//! Shared application state + the blocking-DB call helper.

use std::sync::{Arc, RwLock};

use lighttrack_billing::BillingRegistry;
use lighttrack_core::PriceBook;
use lighttrack_store::{Store, StoreError};

use crate::alerts::Alerter;
use crate::auth::AuthMode;
use crate::collective::Collective;
use crate::error::ApiError;
use crate::idempotency::SeenWebhooks;
use crate::redact::Redactor;
use crate::rejections::RejectionLedger;

// The per-project policy cache lives in its own module; re-exported so callers keep one address.
pub(crate) use crate::policy_cache::{project_policy_for, ProjectPolicy, ProjectPolicyCache};

#[derive(Clone)]
pub(crate) struct AppState {
    pub(crate) store: Arc<dyn Store + Send + Sync>,
    /// DB-backed price book, hot-swappable via `PUT /v1/prices/:provider/:model`.
    pub(crate) prices: Arc<RwLock<PriceBook>>,
    pub(crate) auth_mode: AuthMode,
    pub(crate) admin_key: Option<String>,
    /// The enrolled local device's bearer key for the relay lease/result endpoints
    /// (`LIGHTTRACK_RELAY_DEVICE_KEY`). Unset ⇒ only admin/dev principals may drive them.
    pub(crate) relay_device_key: Option<String>,
    /// Fixed per-request cost stamped on relay-run events (`LIGHTTRACK_RELAY_FLAT_COST_USD`,
    /// default $1.00). Subscription runs have no metered price; a flat rate gives a solid usage
    /// overview until token-precise costing is worth wiring up (docs/RELAY.md).
    pub(crate) relay_flat_cost: f64,
    /// Best-effort breach-alert delivery (webhook / ntfy), configured from env.
    pub(crate) alerts: Arc<Alerter>,
    /// Optional PII redaction of captured input/output on ingest, configured from env.
    pub(crate) redact: Arc<Redactor>,
    /// Per-project payload-persistence policies (the stored `Project.redaction` field), cached so the
    /// ingest hot path doesn't pay a store read per event. See [`ProjectPolicyCache`] for the freshness
    /// contract — this used to be a plain map that never invalidated, which meant *tightening* a
    /// project's redaction for compliance did nothing until the process restarted.
    pub(crate) project_policies: Arc<ProjectPolicyCache>,
    /// Configured billing-webhook sources (Stripe/Polar), keyed by provider.
    pub(crate) billing: Arc<BillingRegistry>,
    /// In-process idempotency for webhook deliveries — collapses provider retries / duplicate
    /// deliveries of the same event so they aren't reprocessed (durable backstop: deterministic
    /// `revenue_events.id` upsert).
    pub(crate) seen_webhooks: Arc<SeenWebhooks>,
    /// Collective Model Intelligence config (opaque contributor id + hub accept flag), from env.
    pub(crate) collective: Arc<Collective>,
    /// Best-effort, process-local ledger of ingest attempts that limit rules rejected (429). Rejected
    /// events are deliberately never stored (they'd corrupt usage/cost), so this counts them out-of-band
    /// so history isn't blind exactly when a cap bites. Resets on restart; entries roll off after 24h.
    pub(crate) rejections: Arc<RejectionLedger>,
    /// Bounded-concurrency gate + deadline for the ingest routes, and the shed/timeout counters
    /// behind `GET /v1/ingest/status`. Admission control for *load*, orthogonal to the spend limits
    /// above — see [`crate::shed`].
    pub(crate) ingest_guard: Arc<crate::shed::IngestGuard>,
    /// Per-source budget for **failed** credential attempts. A third, independent axis: `ingest_guard`
    /// bounds concurrent load and the limit rules bound spend, but neither bounded how fast an
    /// attacker could guess the (operator-chosen, possibly weak) admin key — see
    /// [`crate::auth_throttle`].
    pub(crate) auth_throttle: Arc<crate::auth_throttle::AuthThrottle>,
    /// Live count of in-flight requests — the activity gauge the quiet-window maintenance sweep
    /// gates on. Fed by a middleware over the WHOLE router (not just ingest), because a long
    /// analytical read is exactly the foreground work a checkpoint must not compete with.
    /// See [`crate::storage`].
    pub(crate) activity: Arc<crate::storage::ActivityGauge>,
    /// The maintenance flight recorder: every pass, including the deferred ones, behind
    /// `GET /v1/storage/status`.
    pub(crate) maintenance: Arc<crate::storage::Maintenance>,
    /// The sweep's configuration as one readable line, so the status surface can say whether
    /// anything will ever checkpoint this database.
    pub(crate) maintenance_desc: String,
    /// Per-(policy, subject) last-applied instants for the margin guardrail pass. Process-local, in
    /// the same spirit as the alert cooldowns: it exists so a policy with a long cooldown does not
    /// rewrite its rule on every sweep tick.
    pub(crate) policy_cooldowns: Arc<crate::margin_guardrails::PolicyCooldowns>,
    /// The posture this process booted in. Read where a decision depends on who can reach the API
    /// at all — today, whether a benchmark may target an endpoint on this machine.
    pub(crate) boot: crate::credential_boundary::Boot,
    /// Track residue (M32): whether outcome-sourced judge trust is only reported beside the
    /// human-sourced verdict, or may stand in where none exists. See [`crate::outcome_trust`].
    pub(crate) outcome_trust: crate::outcome_trust::OutcomeTrustMode,
}

/// A numeric setting from env, or `default` — and a *warning* when the variable is set to something
/// that is not a number. The `.parse().ok()` idiom this replaces treated `=60s` exactly like unset,
/// so an operator's override was silently not in force while the banner still described the default
/// they thought they had changed.
pub(crate) fn env_parsed<T: std::str::FromStr + std::fmt::Display + Copy>(
    key: &str,
    default: T,
) -> T {
    match std::env::var(key) {
        Ok(raw) if !raw.trim().is_empty() => raw.trim().parse::<T>().unwrap_or_else(|_| {
            tracing::warn!(
                var = key, value = %raw, default = %default,
                "setting is not a number; using the default"
            );
            default
        }),
        _ => default,
    }
}

/// Run a blocking store call on the blocking pool and flatten the two error layers.
pub(crate) async fn spawn_db<T, F>(f: F) -> Result<T, ApiError>
where
    F: FnOnce() -> Result<T, StoreError> + Send + 'static,
    T: Send + 'static,
{
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| ApiError::internal(format!("task join error: {e}")))?
        .map_err(ApiError::from)
}

/// [`spawn_db`] for the ingest doors: the closure owns the request's shed permit, so the permit is
/// released when the store work ends rather than when the HTTP wait times out (see `shed::permit`).
pub(crate) async fn spawn_db_held<T, F>(
    held: crate::shed::IngestPermit,
    f: F,
) -> Result<T, ApiError>
where
    F: FnOnce() -> Result<T, StoreError> + Send + 'static,
    T: Send + 'static,
{
    spawn_db(move || {
        let _held = held;
        f()
    })
    .await
}
