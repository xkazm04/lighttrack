//! [`ParseError`]: why a string is not a timestamp, in chrono's words.
//!
//! The message is part of the wire contract: a rejected timestamp in a request body reaches the
//! client as `serde_json`'s text around this `Display`, and `parse_ts` puts it in a store error.

use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum ParseErrorKind {
    OutOfRange,
    Impossible,
    Invalid,
    TooShort,
    TooLong,
}

/// A timestamp or date string that did not parse.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ParseError(pub(crate) ParseErrorKind);

pub(crate) const OUT_OF_RANGE: ParseError = ParseError(ParseErrorKind::OutOfRange);
pub(crate) const IMPOSSIBLE: ParseError = ParseError(ParseErrorKind::Impossible);
pub(crate) const INVALID: ParseError = ParseError(ParseErrorKind::Invalid);
pub(crate) const TOO_SHORT: ParseError = ParseError(ParseErrorKind::TooShort);
pub(crate) const TOO_LONG: ParseError = ParseError(ParseErrorKind::TooLong);

pub(crate) type ParseResult<T> = Result<T, ParseError>;

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self.0 {
            ParseErrorKind::OutOfRange => "input is out of range",
            ParseErrorKind::Impossible => "no possible date and time matching input",
            ParseErrorKind::Invalid => "input contains invalid characters",
            ParseErrorKind::TooShort => "premature end of input",
            ParseErrorKind::TooLong => "trailing input",
        })
    }
}

impl std::error::Error for ParseError {}
