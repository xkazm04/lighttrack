//! Where an alert goes: one routing destination.
//!
//! Split from [`crate::alert`] because it is a different thing with a different lifecycle — an
//! [`Alert`](crate::Alert) is an event that happened, a [`AlertChannel`] is configuration an
//! operator wrote. `project_id: None` means **global**, which is exactly what the env-configured
//! destinations have always been; the API synthesises those rather than storing them, so adding
//! this table changes nothing for a deployment that has not created a channel.

use crate::time::Timestamp;
use serde::{Deserialize, Serialize};

use crate::alert::{AlertKind, Severity};

/// Where an alert goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ChannelKind {
    /// A JSON POST, signed (see `X-LightTrack-Signature` in `docs/ALERTS.md`).
    Webhook,
    /// A plain-text POST to an ntfy topic URL.
    Ntfy,
    /// Resend's REST API; `target` is the recipient address.
    Email,
}

impl ChannelKind {
    pub fn as_str(self) -> &'static str {
        match self {
            ChannelKind::Webhook => "webhook",
            ChannelKind::Ntfy => "ntfy",
            ChannelKind::Email => "email",
        }
    }

    pub fn from_wire(s: &str) -> Option<Self> {
        match s {
            "webhook" => Some(ChannelKind::Webhook),
            "ntfy" => Some(ChannelKind::Ntfy),
            "email" => Some(ChannelKind::Email),
            _ => None,
        }
    }
}

/// One routing destination. `project_id: None` means **global** — it receives every project's
/// alerts, which is exactly what the env-configured channels have always been.
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct AlertChannel {
    #[serde(default = "crate::new_id")]
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    pub kind: ChannelKind,
    /// The URL (webhook/ntfy) or address (email) alerts are sent to.
    pub target: String,
    /// The **derived signing key** for this channel's webhook signature: `sha256(secret)` as hex.
    ///
    /// The plaintext secret is minted server-side, returned exactly once on create (mirroring the
    /// API-key show-once pattern) and never stored, so a database leak does not hand out the shared
    /// secret an operator may have reused. A receiver derives the same key from the secret it was
    /// shown. Never serialized outward — see [`AlertChannel::redacted`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret_hash: Option<String>,
    /// The previous signing key, kept live through a rotation so in-flight receivers that have not
    /// picked up the new secret still verify. Deliveries carry a `v1=` value for each.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prev_secret_hash: Option<String>,
    /// When the previous key stops being signed for (the declared rotation overlap). `None` with a
    /// `prev_secret_hash` present means no expiry was declared, so it stays live; a rotation always
    /// declares one. See [`AlertChannel::live_prev_secret`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prev_secret_expires_at: Option<Timestamp>,
    /// Output-only: whether deliveries are signed. Set by [`AlertChannel::redacted`] (which strips
    /// the keys), so a read can still say `signed: false` for a channel an operator should harden.
    /// Never stored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signed: Option<bool>,
    #[serde(default)]
    pub min_severity: Severity,
    /// Which kinds this channel wants. Empty = every kind.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub kinds: Vec<AlertKind>,
    #[serde(default = "yes")]
    pub enabled: bool,
    #[serde(default = "Timestamp::now")]
    pub created_at: Timestamp,
}

impl AlertChannel {
    /// Should this channel receive `alert`? Severity floor first, then the kind filter — an empty
    /// filter means "everything", which is what a channel created without one is asking for.
    pub fn accepts(&self, kind: AlertKind, severity: Severity) -> bool {
        self.enabled
            && severity >= self.min_severity
            && (self.kinds.is_empty() || self.kinds.contains(&kind))
    }

    /// A copy safe to hand back over HTTP: the signing keys are stripped, because a channel read
    /// is not a secret read.
    pub fn redacted(&self) -> Self {
        Self {
            signed: Some(self.secret_hash.is_some()),
            secret_hash: None,
            prev_secret_hash: None,
            ..self.clone()
        }
    }

    /// The previous signing key, only while its declared overlap has not lapsed. Deliveries carry
    /// a `v1=` for it so a receiver that has not yet picked up the new secret still verifies —
    /// and stop carrying it afterwards, so a retired secret does not stay accepted forever.
    pub fn live_prev_secret(&self, now: Timestamp) -> Option<&str> {
        let prev = self.prev_secret_hash.as_deref()?;
        match self.prev_secret_expires_at {
            Some(until) if until <= now => None,
            _ => Some(prev),
        }
    }

    /// Reject a destination that cannot mean anything for this kind before it is ever stored.
    /// Scheme/address vetting is a *delivery-time* concern and lives in the API (`alerts::vet`); this
    /// is the shape check the store depends on.
    pub fn validate(&self) -> Result<(), String> {
        if self.target.trim().is_empty() {
            return Err("channel target must not be empty".into());
        }
        match self.kind {
            ChannelKind::Webhook | ChannelKind::Ntfy => {
                if !self.target.starts_with("http://") && !self.target.starts_with("https://") {
                    return Err(format!(
                        "{} target must be an http(s) URL, got '{}'",
                        self.kind.as_str(),
                        self.target
                    ));
                }
            }
            ChannelKind::Email => {
                if !self.target.contains('@') {
                    return Err(format!("email target '{}' is not an address", self.target));
                }
            }
        }
        Ok(())
    }
}

fn yes() -> bool {
    true
}

/// A channel's stored routing filters, decoded **fail-closed**. A stored row must stay readable when
/// a newer release wrote a level or kind this build does not know, but "unknown" may never *widen*
/// who gets paged:
/// - an unknown severity floor reads as [`Severity::Critical`] (the most restrictive);
/// - unknown kinds are dropped from the filter, and a filter that named kinds but kept none (or is
///   unparseable) leaves the channel **disabled** rather than "every kind".
///
/// `degraded` tells the backend to force `enabled = false` for the last case.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecodedFilters {
    pub min_severity: Severity,
    pub kinds: Vec<AlertKind>,
    pub degraded: bool,
}

impl DecodedFilters {
    /// `floor` is the stored severity text (`None` = column absent, the default floor);
    /// `kinds_json` is the stored JSON array (`None` = no filter, every kind).
    pub fn decode(floor: Option<&str>, kinds_json: Option<&str>) -> Self {
        let min_severity = match floor {
            None => Severity::default(),
            Some(s) => Severity::parse(s).unwrap_or(Severity::Critical),
        };
        let Some(raw) = kinds_json else {
            return Self {
                min_severity,
                kinds: Vec::new(),
                degraded: false,
            };
        };
        match serde_json::from_str::<Vec<String>>(raw) {
            Ok(names) => {
                let kinds: Vec<AlertKind> = names
                    .iter()
                    .filter_map(|s| AlertKind::from_wire(s))
                    .collect();
                let degraded = kinds.is_empty() && !names.is_empty();
                Self {
                    min_severity,
                    kinds,
                    degraded,
                }
            }
            Err(_) => Self {
                min_severity,
                kinds: Vec::new(),
                degraded: true,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn channel(kind: ChannelKind, target: &str) -> AlertChannel {
        AlertChannel {
            id: "c1".into(),
            project_id: None,
            kind,
            target: target.into(),
            secret_hash: Some("deadbeef".into()),
            prev_secret_hash: None,
            prev_secret_expires_at: None,
            signed: None,
            min_severity: Severity::Info,
            kinds: Vec::new(),
            enabled: true,
            created_at: Timestamp::now(),
        }
    }
    #[test]
    fn a_floor_and_a_kind_filter_both_narrow() {
        let mut c = channel(ChannelKind::Webhook, "https://example.test/hook");
        c.min_severity = Severity::Critical;
        assert!(c.accepts(AlertKind::LimitBreach, Severity::Critical));
        assert!(!c.accepts(AlertKind::LimitWarning, Severity::Warning));

        c.min_severity = Severity::Info;
        c.kinds = vec![AlertKind::ScoreDrop];
        assert!(c.accepts(AlertKind::ScoreDrop, Severity::Info));
        assert!(
            !c.accepts(AlertKind::LimitBreach, Severity::Critical),
            "a kind filter excludes even a louder alert"
        );

        c.enabled = false;
        c.kinds.clear();
        assert!(!c.accepts(AlertKind::ScoreDrop, Severity::Critical));
    }
    /// Handing a channel back over HTTP must never hand back what signs its deliveries.
    #[test]
    fn redaction_strips_both_signing_keys() {
        let mut c = channel(ChannelKind::Webhook, "https://example.test/hook");
        c.prev_secret_hash = Some("f00d".into());
        let r = c.redacted();
        assert!(r.secret_hash.is_none() && r.prev_secret_hash.is_none());
        assert_eq!(r.target, c.target);
    }
    /// The previous key signs only for its declared overlap; one with no declared expiry (a row
    /// older than rotation) stays live, as it always did.
    #[test]
    fn the_previous_key_signs_only_inside_its_overlap() {
        let now = Timestamp::now();
        let mut c = channel(ChannelKind::Webhook, "https://example.test/hook");
        assert_eq!(c.live_prev_secret(now), None, "no previous key");
        c.prev_secret_hash = Some("f00d".into());
        assert_eq!(c.live_prev_secret(now), Some("f00d"), "no expiry declared");
        c.prev_secret_expires_at = Some(now + crate::time::Duration::seconds(5));
        assert_eq!(c.live_prev_secret(now), Some("f00d"));
        assert_eq!(
            c.live_prev_secret(now + crate::time::Duration::seconds(5)),
            None,
            "the instant the overlap ends the key is retired"
        );
    }
    #[test]
    fn redaction_reports_whether_the_channel_is_signed() {
        let mut c = channel(ChannelKind::Webhook, "https://example.test/hook");
        assert_eq!(c.redacted().signed, Some(true));
        c.secret_hash = None;
        assert_eq!(c.redacted().signed, Some(false));
    }
    #[test]
    fn an_unknown_floor_reads_as_the_most_restrictive() {
        let d = DecodedFilters::decode(Some("urgent"), None);
        assert_eq!(d.min_severity, Severity::Critical);
        assert!(!d.degraded);
        assert_eq!(
            DecodedFilters::decode(Some("warning"), None).min_severity,
            Severity::Warning
        );
        assert_eq!(
            DecodedFilters::decode(None, None).min_severity,
            Severity::Info
        );
    }
    #[test]
    fn an_unknown_kind_never_widens_the_filter() {
        // A known kind next to an unknown one keeps just the known one.
        let d = DecodedFilters::decode(Some("info"), Some(r#"["score_drop","future_kind"]"#));
        assert_eq!(d.kinds, vec![AlertKind::ScoreDrop]);
        assert!(!d.degraded);
        // All-unknown, or unparseable, must match nothing: the channel loads disabled.
        for raw in [r#"["future_kind"]"#, "not json"] {
            let d = DecodedFilters::decode(Some("info"), Some(raw));
            assert!(d.kinds.is_empty() && d.degraded, "{raw}");
        }
        // An explicitly empty list is the "no filter" a channel created without one stores.
        assert!(!DecodedFilters::decode(Some("info"), Some("[]")).degraded);
    }
    #[test]
    fn a_target_that_cannot_mean_anything_is_refused() {
        assert!(channel(ChannelKind::Webhook, "https://ok.test/h")
            .validate()
            .is_ok());
        assert!(channel(ChannelKind::Webhook, "ops@example.test")
            .validate()
            .is_err());
        assert!(channel(ChannelKind::Email, "ops@example.test")
            .validate()
            .is_ok());
        assert!(channel(ChannelKind::Email, "https://ok.test/h")
            .validate()
            .is_err());
        assert!(channel(ChannelKind::Ntfy, "  ").validate().is_err());
    }
}
