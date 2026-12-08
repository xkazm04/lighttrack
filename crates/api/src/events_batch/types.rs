//! The batch door's result shapes.

use serde::Serialize;

use lighttrack_core::LimitStatus;

/// One item's outcome, tagged so a client can branch on `status`:
/// - `accepted`: stored (with its resolved `cost_usd`) — or an acknowledged **replay** of an
///   already-stored event (`duplicate: true`), so a retried batch never double-counts;
/// - `rejected`: an enforcing limit breach turned it away (not stored) — the same condition the
///   single-event path returns 429 for;
/// - `invalid`: it failed validation or a store constraint — the batch analogue of a 400/409.
///   Never stored.
///
/// Every variant carries `index` (the item's position in the request array), so positional
/// correlation is explicit rather than load-bearing-but-unstated, and non-accepted variants carry a
/// stable machine-readable `code` (the same taxonomy the single-event path returns:
/// `bad_request` | `ts_too_old` | `ts_too_new` | `project_disabled` | `conflict` | `rate_limited` |
/// `internal`) so a client can branch without substring-matching English prose. A key that lacks
/// the `ingest` scope is refused for the whole request with 403, as on the single-event door —
/// it is a fact about the key, not about any item.
#[derive(Serialize)]
#[serde(tag = "status", rename_all = "lowercase")]
pub(crate) enum BatchItem {
    Accepted {
        index: usize,
        id: String,
        cost_usd: Option<f64>,
        /// `true` when this item was a replay of an already-recorded event (same id, same logical
        /// payload): the original outcome is acknowledged, nothing is double-counted.
        #[serde(skip_serializing_if = "std::ops::Not::not")]
        duplicate: bool,
        #[serde(skip_serializing_if = "Vec::is_empty")]
        breached: Vec<LimitStatus>,
    },
    Rejected {
        index: usize,
        id: String,
        code: &'static str,
        reason: String,
        breached: Vec<LimitStatus>,
        /// Seconds to wait before retrying this item — short for a graduated throttle shed,
        /// window-scaled for a hard cap. Mirrors the single-event path's `Retry-After` header, which
        /// a multi-status batch response has no way to carry per item.
        #[serde(skip_serializing_if = "Option::is_none")]
        retry_after_secs: Option<u64>,
        /// `true` when this item was shed by graduated throttling rather than stopped by a breached
        /// cap: nothing is over budget, and siblings in the same batch were still accepted.
        #[serde(skip_serializing_if = "std::ops::Not::not")]
        shed: bool,
    },
    Invalid {
        index: usize,
        /// The client-supplied event id, when the item was well-formed enough to have one.
        #[serde(skip_serializing_if = "Option::is_none")]
        id: Option<String>,
        code: &'static str,
        reason: String,
    },
}

#[derive(Serialize)]
pub(crate) struct BatchResponse {
    pub(crate) accepted: usize,
    pub(crate) rejected: usize,
    pub(crate) invalid: usize,
    pub(crate) results: Vec<BatchItem>,
}
