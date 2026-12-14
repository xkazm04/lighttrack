//! One lint finding: which `MF-*` rule, how bad, where, and what to do about it.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    Info,
    Warn,
    Error,
}

impl Severity {
    pub fn as_str(self) -> &'static str {
        match self {
            Severity::Info => "info",
            Severity::Warn => "warn",
            Severity::Error => "error",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Finding {
    /// The rule id, e.g. `MF-NAME-01`.
    pub rule: String,
    pub severity: Severity,
    /// What the finding is about: a tool or operation name, optionally with a JSON Pointer.
    pub at: String,
    pub message: String,
}

impl Finding {
    pub fn new(
        rule: &str,
        severity: Severity,
        at: impl Into<String>,
        msg: impl Into<String>,
    ) -> Self {
        Finding {
            rule: rule.to_string(),
            severity,
            at: at.into(),
            message: msg.into(),
        }
    }

    pub fn is_error(&self) -> bool {
        self.severity == Severity::Error
    }
}

/// Sort findings into the order they are printed: errors first, then by rule and location, so two
/// runs over one file print the same text.
pub fn sort(findings: &mut [Finding]) {
    findings.sort_by(|a, b| {
        b.severity
            .cmp(&a.severity)
            .then_with(|| a.rule.cmp(&b.rule))
            .then_with(|| a.at.cmp(&b.at))
            .then_with(|| a.message.cmp(&b.message))
    });
}
