//! Whether outcome-sourced judge trust is only reported, or may stand in for a missing human one
//! (track residue, M32; decision D-residue-4).
//!
//! `LIGHTTRACK_OUTCOME_TRUST=report|gate`, default `report`. Under `report` the outcome-sourced
//! verdict rides beside `trust` as `outcome_trust` and decides nothing. Under `gate` it becomes
//! `trust` **only when no human-sourced calibration exists** for the same judge, rubric and
//! dimension; a human measurement, trusted or not, is never overruled. Neither mode touches the
//! trust rule itself or `gate::decide`.

/// The env var read once at boot.
pub(crate) const OUTCOME_TRUST_ENV: &str = "LIGHTTRACK_OUTCOME_TRUST";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum OutcomeTrustMode {
    #[default]
    Report,
    Gate,
}

impl OutcomeTrustMode {
    /// The mode a raw setting names. An unrecognized value is `Report` plus the sentence to warn
    /// with: the stricter reading, said out loud, rather than a typo that quietly lets
    /// outcome-sourced trust open a gate — or quietly does not.
    pub(crate) fn parse(raw: Option<&str>) -> (Self, Option<String>) {
        match raw.map(str::trim).filter(|s| !s.is_empty()) {
            None => (Self::Report, None),
            Some(v) if v.eq_ignore_ascii_case("report") => (Self::Report, None),
            Some(v) if v.eq_ignore_ascii_case("gate") => (Self::Gate, None),
            Some(v) => (
                Self::Report,
                Some(format!(
                    "{OUTCOME_TRUST_ENV}='{v}' is not 'report' or 'gate'; using 'report'"
                )),
            ),
        }
    }

    pub(crate) fn from_env() -> Self {
        let (mode, warning) = Self::parse(std::env::var(OUTCOME_TRUST_ENV).ok().as_deref());
        if let Some(w) = warning {
            tracing::warn!("{w}");
        }
        mode
    }

    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Report => "report",
            Self::Gate => "gate",
        }
    }

    /// May an outcome-sourced verdict stand in where no human-sourced one exists?
    pub(crate) fn gates(self) -> bool {
        self == Self::Gate
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_and_every_unrecognized_value_only_report() {
        assert_eq!(
            OutcomeTrustMode::parse(None),
            (OutcomeTrustMode::Report, None)
        );
        assert_eq!(
            OutcomeTrustMode::parse(Some("  ")),
            (OutcomeTrustMode::Report, None)
        );
        assert_eq!(
            OutcomeTrustMode::parse(Some("GATE")).0,
            OutcomeTrustMode::Gate
        );
        assert_eq!(
            OutcomeTrustMode::parse(Some("report")).0,
            OutcomeTrustMode::Report
        );
        let (mode, warning) = OutcomeTrustMode::parse(Some("yes"));
        assert_eq!(mode, OutcomeTrustMode::Report);
        assert!(warning.is_some_and(|w| w.contains("'yes'")));
        assert!(OutcomeTrustMode::Gate.gates() && !OutcomeTrustMode::Report.gates());
    }
}
