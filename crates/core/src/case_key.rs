//! The identity of a benchmark case, as the calibration code groups by it.
//!
//! Several verdicts are given on one case (one per target of a comparison), and they are
//! correlated: a κ interval resamples whole cases, a label queue spreads across cases before one
//! repeats, and a label split keeps every cell of a case in the same half. All three must agree on
//! what "the same case" is, so the key is built here and nowhere else.
//!
//! Today a case has no id of its own; it is its 1-based position in its benchmark's dataset. When
//! cases gain stable ids this function is the one place that changes.

/// `"<benchmark_id>:<case_index>"`.
pub fn case_key(benchmark_id: &str, case_index: u32) -> String {
    format!("{benchmark_id}:{case_index}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_case_is_its_benchmark_and_its_position() {
        assert_eq!(case_key("b1", 7), "b1:7");
        assert_ne!(case_key("b1", 7), case_key("b2", 7));
    }
}
