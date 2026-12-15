//! LightTrack's one time type, and everything that reads or writes it.
//!
//! [`Timestamp`] replaced chrono's `DateTime<Utc>` across the workspace (D73) when chrono was
//! flagged unmaintained (RUSTSEC-2026-0543). The replacement is held to chrono's behaviour, not
//! approximated: the storage bytes, the JSON wire form, the JSON Schema, what each parser accepts
//! and the error text it refuses with, `.timestamp*()` on negative instants, day buckets, duration
//! bounds, leap seconds and the min/max sentinels are each pinned by the golden record chrono
//! itself wrote (`crates/core/tests/time_golden`).
//!
//! The calendar, the RFC 3339 reader and writer and the leap-second arithmetic are a port of the
//! parts of chrono 0.4.45 the workspace used (MIT OR Apache-2.0, the workspace's own licence).
//! Copyright (c) 2014--2026, Kang Seonghoon and contributors; chrono's licence, with its copyright
//! and permission notices, is kept beside this module in `LICENSE-chrono.txt`, as both licences
//! require for a copy of substantial portions.
//! jiff provides the clock and the conversions to `jiff::Timestamp` / `jiff::SignedDuration`; it
//! is not the representation, because its range stops at 9999-12-30T22:00:00.999999999Z and it has
//! no leap second, and chrono accepted and stored both.
//!
//! Everything is UTC. There is no time-zone type: a `Timestamp` is an instant and a [`Date`] is a
//! UTC calendar day.

mod arith;
mod civil;
mod date;
mod duration;
mod duration_ops;
mod error;
mod fmt;
mod parse;
mod parse_relaxed;
mod scan;
mod strftime;
mod timestamp;
mod wire;

pub use date::Date;
pub use duration::{Duration, OutOfRangeError};
pub use error::ParseError;
pub use fmt::SecondsFormat;
pub use strftime::Formatted;
pub use timestamp::Timestamp;
