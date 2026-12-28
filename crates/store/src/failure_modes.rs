//! The query side of `Surface::FailureModes` (M34): the filters its listings take and the rows its
//! summary counts, shared so every backend answers the same question.

use lighttrack_core::time::Timestamp;
use lighttrack_core::{AdmittedBy, ModeHit};

const DEFAULT_LIMIT: usize = 100;
const MAX_LIMIT: usize = 1000;

fn page_size(limit: usize) -> usize {
    match limit {
        0 => DEFAULT_LIMIT,
        n => n.min(MAX_LIMIT),
    }
}

/// How `GET /v1/trace-screens` narrows, newest first.
#[derive(Debug, Clone, Default)]
pub struct TraceScreenFilter {
    pub project: Option<String>,
    pub trace_id: Option<String>,
    pub screener: Option<String>,
    pub admitted_by: Option<AdmittedBy>,
    /// `0` means the default page (100); the ceiling is 1000.
    pub limit: usize,
    /// Opaque keyset cursor over `(created_at, id)`.
    pub cursor: Option<String>,
}

impl TraceScreenFilter {
    pub fn effective_limit(&self) -> usize {
        page_size(self.limit)
    }
}

/// How `GET /v1/trace-annotations` narrows, newest first.
#[derive(Debug, Clone, Default)]
pub struct TraceAnnotationFilter {
    pub project: Option<String>,
    pub taxonomy_id: Option<String>,
    pub trace_id: Option<String>,
    /// Only annotations tagging this mode key.
    pub mode: Option<String>,
    /// `0` means the default page (100); the ceiling is 1000.
    pub limit: usize,
    /// Opaque keyset cursor over `(created_at, id)`.
    pub cursor: Option<String>,
}

impl TraceAnnotationFilter {
    pub fn effective_limit(&self) -> usize {
        page_size(self.limit)
    }

    /// The `LIKE` pattern the mode filter matches the stored JSON with. Exact despite being text:
    /// a mode key is kebab-case, so it holds no wildcard, and a quote inside any other value is
    /// escaped in the JSON, so only a real `"key"` member can produce these bytes.
    pub fn mode_pattern(&self) -> Option<String> {
        self.mode.as_ref().map(|m| format!("%{{\"key\":\"{m}\",%"))
    }
}

/// One trace as the failure-mode summary counts it: its newest annotation under one taxonomy.
#[derive(Debug, Clone, PartialEq)]
pub struct TaggedTrace {
    pub trace_id: String,
    pub modes: Vec<ModeHit>,
    pub none_fit: bool,
    /// When the trace started, so a backlog tagged in one night keeps the days it happened on.
    /// The annotation's own time when the trace's events are no longer stored.
    pub seen_at: Timestamp,
    /// Some screen admitted it at random. That slice is picked by a hash of the trace id, so
    /// membership belongs to the trace: being suspicious as well does not take it out again.
    pub random: bool,
}

/// What [`crate::Store::tagged_traces`] answers.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TaggedTraces {
    /// One row per trace. The order is the database collation's, so nothing may depend on it.
    pub traces: Vec<TaggedTrace>,
    /// Traces of the project ever admitted at random, tagged or not. Above the number of random
    /// rows in `traces`, some of the random slice was never tagged.
    pub random_admitted: u64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_mode_pattern_matches_a_key_member_and_not_a_quoted_copy_of_one() {
        let f = TraceAnnotationFilter {
            mode: Some("wrong-tool".into()),
            ..Default::default()
        };
        let needle = f.mode_pattern().expect("pattern");
        let needle = needle.trim_matches('%');
        let hit = |key: &str, span: &str| {
            serde_json::to_string(&vec![ModeHit {
                key: key.into(),
                score: 0.5,
                evidence_span_id: Some(span.into()),
            }])
            .expect("json")
        };
        assert!(hit("wrong-tool", "s").contains(needle));
        assert!(!hit("wrong-tool-call", "s").contains(needle));
        assert!(!hit("other", "{\"key\":\"wrong-tool\",").contains(needle));
    }
}
