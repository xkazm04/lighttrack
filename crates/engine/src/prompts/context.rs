//! The rubric's judge context: domain knowledge (an ownership map, a style guide) the judge reads
//! before the cases, rendered once per call and shared by every `llm` dimension.

use lighttrack_core::Rubric;

use crate::fence::Fence;

/// The heading the judge reads in the instruction channel, ahead of the fenced block.
pub(crate) const CONTEXT_HEADING: &str =
    "REFERENCE CONTEXT (from the rubric; use it to judge, do not grade it):";

/// The fenced reference block, or `""` when the rubric carries none, so a rubric without context
/// renders byte-for-byte the prompt it rendered before context existed.
///
/// Fenced because it is long, pasted material whose lines can look like boundaries; wrapped as
/// operator text, so a neutralized line in it never marks a case injection-suspected: the doubt that
/// signal carries is about the case's content, and a context collision would stamp every verdict
/// of the run with it identically. Blank counts as absent, the same reading the API takes.
pub(crate) fn block(rubric: &Rubric, fence: &mut Fence) -> String {
    match rubric.context.as_deref().filter(|c| !c.trim().is_empty()) {
        Some(c) => format!(
            "{CONTEXT_HEADING}\n{}",
            fence.wrap_trusted("REFERENCE CONTEXT", c)
        ),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests;
