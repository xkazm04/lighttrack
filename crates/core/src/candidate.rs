//! The answer a benchmark target gave for one case, kept on its score so a reader can see *what*
//! was judged, not only the verdict. Capped: a score row is not a transcript store, and an unbounded
//! answer would make every `GET /v1/scores?run=` page as large as the slowest model's longest reply.

use serde::{Deserialize, Serialize};

/// Longest answer kept, in chars. Past it the text is cut on a char boundary and `truncated` is set.
pub const MAX_CANDIDATE_CHARS: usize = 8192;

/// Wire form: `detail.candidate = {"text": "...", "truncated": true}`; `truncated` is omitted when
/// false, and `candidate` itself is omitted when the answer was not stored (`--no-store-answers`, a
/// mode that judges a stored output, or a score written before answers were kept).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Candidate {
    pub text: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub truncated: bool,
}

impl Candidate {
    /// The answer as stored: at most [`MAX_CANDIDATE_CHARS`], marked when cut.
    pub fn capped(text: &str) -> Candidate {
        match text.char_indices().nth(MAX_CANDIDATE_CHARS) {
            Some((cut, _)) => Candidate {
                text: text[..cut].to_string(),
                truncated: true,
            },
            None => Candidate {
                text: text.to_string(),
                truncated: false,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_answer_is_kept_whole_and_truncated_is_omitted_on_the_wire() {
        let c = Candidate::capped("{\"kind\":\"bug\"}");
        assert!(!c.truncated);
        assert_eq!(
            serde_json::to_value(&c).unwrap(),
            serde_json::json!({"text": "{\"kind\":\"bug\"}"})
        );
    }

    #[test]
    fn long_answer_is_cut_on_a_char_boundary_and_marked() {
        let long = "é".repeat(MAX_CANDIDATE_CHARS + 5);
        let c = Candidate::capped(&long);
        assert!(c.truncated);
        assert_eq!(c.text.chars().count(), MAX_CANDIDATE_CHARS);
    }
}
