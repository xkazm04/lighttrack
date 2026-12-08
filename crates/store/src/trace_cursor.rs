//! The trace-listing keyset cursor.
//!
//! Trace pages are keyed on `(first_seen, trace_id)` descending, where `first_seen` is the
//! `MIN(received_at)` of the trace's spans: the server arrival of its first span. It is the one
//! trace-level value a late span cannot move (a later arrival can only raise a `MAX`, never lower
//! the `MIN`), so a trace that gains a span mid-traversal keeps its position instead of jumping
//! ahead of the cursor and never being served. The previous key, `MAX(ts)`, did exactly that.
//!
//! Wire shape: the shared `(ts, id)` event cursor ([`crate::codec`]) with the leading component
//! tagged `v2:`. A cursor minted before this change carries a bare `MAX(ts)` and decodes as
//! [`Position::Legacy`]; it is still honoured, as a `first_seen` bound. Because
//! `first_seen <= ended`, that can only re-serve a trace once at the seam, never skip one.

use crate::codec::{decode_event_cursor, encode_event_cursor};

const V2: &str = "v2:";

/// A decoded trace-page position: the `first_seen` bound and the trace id to continue after.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Position {
    pub first_seen: String,
    pub trace_id: String,
    /// Minted by a build that keyed on `MAX(ts)`; honoured for compatibility.
    pub legacy: bool,
}

/// Mint the cursor for the page ending at `(first_seen, trace_id)`.
pub fn encode(first_seen: &str, trace_id: &str) -> String {
    encode_event_cursor(&format!("{V2}{first_seen}"), trace_id)
}

/// Decode a cursor from either generation; `None` when it is neither.
pub fn decode(cursor: &str) -> Option<Position> {
    let (ts, trace_id) = decode_event_cursor(cursor)?;
    Some(match ts.strip_prefix(V2) {
        Some(first_seen) => Position {
            first_seen: first_seen.to_string(),
            trace_id,
            legacy: false,
        },
        None => Position {
            first_seen: ts,
            trace_id,
            legacy: true,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_and_still_reads_the_old_shape() {
        let c = encode("2026-05-31T00:07:14.110948400Z", "t-1");
        let p = decode(&c).unwrap();
        assert_eq!(p.first_seen, "2026-05-31T00:07:14.110948400Z");
        assert_eq!(p.trace_id, "t-1");
        assert!(!p.legacy);

        let old = encode_event_cursor("2026-05-31T00:07:14.110948400Z", "t-2");
        let p = decode(&old).unwrap();
        assert!(p.legacy);
        assert_eq!(p.trace_id, "t-2");
        assert!(decode("zz").is_none());
    }
}
