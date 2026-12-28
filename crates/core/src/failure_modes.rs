//! Failure modes: the named, versioned ways a project's traces go wrong, and which traces show them.
//!
//! A mean score says how often answers are bad; it does not say *how* they are bad. A
//! [`FailureTaxonomy`] is a list of named modes written bottom-up from real traces. While it is a
//! draft it may be edited; once frozen it never changes, because every [`TraceAnnotation`] is
//! counted under the version it names and an edited definition would re-mean counts already read.
//! A changed list is a new version under the same name.

use serde::{Deserialize, Serialize};

use crate::time::Timestamp;

/// Most modes one taxonomy may hold. The whole list travels in every tagging prompt.
pub const MAX_FAILURE_MODES: usize = 40;
/// Most example traces one mode may cite.
pub const MAX_MODE_EXAMPLES: usize = 10;

#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum TaxonomyStatus {
    /// Editable, and refused as the target of an annotation.
    #[default]
    Draft,
    /// Immutable. The only state traces may be tagged against.
    Frozen,
}

impl TaxonomyStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            TaxonomyStatus::Draft => "draft",
            TaxonomyStatus::Frozen => "frozen",
        }
    }
}

/// One named way a trace goes wrong.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct FailureMode {
    /// Lowercase kebab-case, unique within the taxonomy. What an annotation cites.
    pub key: String,
    pub title: String,
    pub definition: String,
    /// What looks like this mode and is not: the half of a definition that keeps two modes apart.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exclusions: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub example_trace_ids: Vec<String>,
}

/// One version of a project's failure-mode list. `(project_id, name, version)` is unique.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct FailureTaxonomy {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub project_id: String,
    pub name: String,
    #[serde(default)]
    pub version: u32,
    #[serde(default)]
    pub status: TaxonomyStatus,
    pub modes: Vec<FailureMode>,
    /// How many traces were read to write this list.
    #[serde(default)]
    pub traces_read: u32,
    /// The position, in reading order, of the trace that last added a mode. Far below
    /// `traces_read` means the reading had stopped finding new ones.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_new_mode_at: Option<u32>,
    /// Who wrote it: a model spec, or a person's name.
    #[serde(default)]
    pub proposed_by: String,
    #[serde(default = "Timestamp::now")]
    pub created_at: Timestamp,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frozen_at: Option<Timestamp>,
    /// The key that froze it, stamped by the server. Agents may freeze, so this is the record of
    /// whether a person ever looked at the names.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frozen_by: Option<String>,
}

/// One mode found in one trace.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ModeHit {
    pub key: String,
    /// The annotator's 0..1 strength. An ordering, not a calibrated probability.
    pub score: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evidence_span_id: Option<String>,
}

/// Which modes of one frozen taxonomy a trace shows. Unique per
/// `(project_id, trace_id, taxonomy_id, evidence_digest)`; writing it again replaces it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TraceAnnotation {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub project_id: String,
    pub trace_id: String,
    pub taxonomy_id: String,
    /// Empty with `none_fit: false` means the annotator saw no failure.
    #[serde(default)]
    pub modes: Vec<ModeHit>,
    /// It failed in a way no mode names. A rising count is the signal to write a new version.
    #[serde(default)]
    pub none_fit: bool,
    pub annotator: String,
    pub evidence_digest: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_usd: Option<f64>,
    #[serde(default = "Timestamp::now")]
    pub created_at: Timestamp,
}
