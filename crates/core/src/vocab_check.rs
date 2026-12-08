//! Test support: proof that a closed vocabulary's hand-written `ALL` lists every variant.
//!
//! A new variant that is not added to `ALL` is silently missing from every validator, filter and
//! error message derived from it. Rust cannot enumerate an enum, so each vocabulary's test pairs a
//! `match` with no wildcard arm (adding a variant breaks the test build until that match is
//! touched) with an explicit `listed` array beside it, and this helper compares the two.

use std::fmt::Debug;

/// `all` must hold exactly the variants in `listed`: same set, no duplicates, none missing.
pub(crate) fn assert_exhaustive<T: Copy + PartialEq + Debug>(all: &[T], listed: &[T]) {
    for (i, v) in all.iter().enumerate() {
        assert!(
            !all[..i].contains(v),
            "{v:?} appears twice in ALL (position {i})"
        );
    }
    for v in listed {
        assert!(
            all.contains(v),
            "{v:?} is a variant but is missing from ALL"
        );
    }
    assert_eq!(
        all.len(),
        listed.len(),
        "ALL has an entry that is not in the variant list: {all:?}"
    );
}
