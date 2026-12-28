//! Delivery follow-through: retry a failed channel, and give the condition back if nobody was told.
//!
//! The ledger's durable gate decides *whether* an alert fires; this module decides what a failed
//! delivery costs. Before it, one failed POST was recorded and forgotten, while the cooldown it had
//! already consumed kept every re-evaluation of the same condition quiet for an hour: a receiver
//! that was down for thirty seconds silenced the alert for sixty minutes, and the only trace was
//! the failed delivery row.
//!
//! * A **transient** failure ([`channels::Fail::Transient`]: transport error, 5xx, 408, 429, a
//!   resolver blip) is retried on [`BACKOFF`] in a background task, so a slow receiver never holds up
//!   the rest of a batch. Each attempt is its own delivery row, labelled `retry n: …`.
//! * A **permanent** failure (policy refusal, 4xx, missing key) is recorded once and not retried.
//! * If **no channel** ended up receiving the alert, the in-process cooldown is released and the
//!   condition is marked undelivered; the next evaluation fires again under a fresh dedup key
//!   (`<key>#retry-<alert id>`) so the failed row cannot suppress it, and a synthetic delivery row
//!   on the failed alert says why.
//!
//! Scope, stated plainly: retry state is **in-process**. A restart during the backoff drops the
//! pending retries, and the "undelivered" mark does not survive it, so after a restart the durable
//! row of an all-failed alert suppresses re-fire until its cooldown expires (the pre-fix
//! behaviour). Closing that needs a store method that releases a ledger row; see docs/ALERTS.md.

use std::time::{Duration, Instant};

use lighttrack_core::{Alert, AlertChannel, Delivery};

use super::{channels, Alerter};
use crate::state::spawn_db;

/// Waits before retry 1, 2, 3 — bounded at 42s in total, so a retry task is short-lived.
pub(super) const BACKOFF: [Duration; 3] = [
    Duration::from_secs(2),
    Duration::from_secs(10),
    Duration::from_secs(30),
];

/// The channel id on the synthetic row recorded when an alert reached nobody.
pub(super) const ALL_FAILED_CHANNEL: &str = "(all channels)";

/// What one pass over a set of channels produced.
pub(super) struct Round {
    pub(super) any_ok: bool,
    /// Channels that failed in a way a later attempt could fix.
    pub(super) retry: Vec<AlertChannel>,
}

impl Alerter {
    /// Deliver to `channels` once, inline; if anything failed transiently, retry it in the
    /// background. Resolves the cooldown question when nothing got through.
    pub(super) async fn deliver_with_followup(
        self: &std::sync::Arc<Self>,
        alert: Alert,
        channels: Vec<AlertChannel>,
    ) {
        let first = self.attempt(&alert, &channels, 0).await;
        if first.retry.is_empty() {
            if !first.any_ok {
                self.give_back(
                    &alert,
                    "every channel refused or rejected it; not retryable",
                )
                .await;
            }
            return;
        }
        let me = std::sync::Arc::clone(self);
        tokio::spawn(async move {
            me.retry(&alert, first.any_ok, first.retry, &BACKOFF).await;
        });
    }

    /// Retry `pending` on `backoff`. Public to the module so a test can run it with no waiting.
    pub(super) async fn retry(
        &self,
        alert: &Alert,
        mut any_ok: bool,
        mut pending: Vec<AlertChannel>,
        backoff: &[Duration],
    ) {
        for (i, wait) in backoff.iter().enumerate() {
            tokio::time::sleep(*wait).await;
            let round = self.attempt(alert, &pending, i as u32 + 1).await;
            any_ok |= round.any_ok;
            pending = round.retry;
            if pending.is_empty() {
                break;
            }
        }
        if !any_ok {
            self.give_back(alert, "every channel failed after retries")
                .await;
        }
    }

    pub(super) async fn attempt(
        &self,
        alert: &Alert,
        channels: &[AlertChannel],
        retry_no: u32,
    ) -> Round {
        let mut round = Round {
            any_ok: false,
            retry: Vec::new(),
        };
        for c in channels {
            let (mut d, transient) = channels::deliver_classified(self, c, alert).await;
            if retry_no > 0 {
                d.status = Some(format!(
                    "retry {retry_no}: {}",
                    d.status.unwrap_or_default()
                ));
            }
            round.any_ok |= d.ok;
            if !d.ok && transient {
                round.retry.push(c.clone());
            }
            self.record(alert, c, &d).await;
        }
        round
    }

    /// Append one delivery outcome to the ledger row. Best-effort like everything here, but never
    /// silent: a record that fails to land says "nobody was told" about an alert that was.
    async fn record(&self, alert: &Alert, c: &AlertChannel, d: &Delivery) {
        let Some(store) = self.store() else { return };
        let (id, d2) = (alert.id.clone(), d.clone());
        if let Err(e) = spawn_db(move || store.mark_delivery(&id, &d2)).await {
            tracing::warn!(
                alert_id = %alert.id, channel = %c.id, delivered_ok = d.ok, error = %e,
                "alert delivery outcome could not be written to the ledger"
            );
        }
    }

    /// Nobody was told. Free the in-process cooldown, remember the condition as undelivered, and
    /// say so on the alert row.
    async fn give_back(&self, alert: &Alert, why: &str) {
        // A re-fired alert carries a `#retry-…` key; the condition's own key is what callers use.
        let base = alert.dedup_key.split("#retry-").next().unwrap_or_default();
        self.release_key(base);
        self.undelivered
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(base.to_string(), Instant::now());
        tracing::warn!(
            alert_id = %alert.id, dedup_key = %alert.dedup_key, reason = why,
            "alert reached no channel; cooldown released so the condition can fire again"
        );
        let d = Delivery {
            channel_id: ALL_FAILED_CHANNEL.into(),
            ok: false,
            status: Some(format!("undelivered: {why}; cooldown released")),
            at: lighttrack_core::time::Timestamp::now(),
        };
        let Some(store) = self.store() else { return };
        let id = alert.id.clone();
        if let Err(e) = spawn_db(move || store.mark_delivery(&id, &d)).await {
            tracing::warn!(alert_id = %alert.id, error = %e, "undelivered mark was not recorded");
        }
    }

    /// Forget the in-process cooldown for `key`.
    pub(super) fn release_key(&self, key: &str) {
        self.last_sent
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(key);
    }

    /// If this condition's last alert reached nobody, give the new one a fresh dedup key so that
    /// alert's durable ledger row (which still sits inside its cooldown) cannot suppress it.
    pub(super) fn rekey_if_undelivered(&self, alert: &mut Alert) {
        let cooldown = self.config.cooldown;
        let mut map = self.undelivered.lock().unwrap_or_else(|p| p.into_inner());
        map.retain(|_, at| at.elapsed() < cooldown);
        if map.remove(&alert.dedup_key).is_some() {
            alert.dedup_key = format!("{}#retry-{}", alert.dedup_key, alert.id);
        }
    }
}
