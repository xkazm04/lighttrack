//! The database these integration tests run against, and the one rule about running without it.
//!
//! Locally an unset `LIGHTTRACK_TEST_DATABASE_URL` skips (a laptop without Postgres stays green).
//! But a job that *requires* the database - CI's `postgres conformance (required)` sets
//! `LIGHTTRACK_REQUIRE_TEST_DATABASE=1` - must never read a missing or misspelled URL as a pass: a
//! skip there is a required check that measured nothing and reported green.

/// The test database URL, or `None` to skip. Panics when the job declared the database required.
pub fn database_url(test: &str) -> Option<String> {
    match std::env::var("LIGHTTRACK_TEST_DATABASE_URL") {
        Ok(u) if !u.trim().is_empty() => Some(u),
        _ => {
            let required =
                std::env::var("LIGHTTRACK_REQUIRE_TEST_DATABASE").is_ok_and(|v| v.trim() == "1");
            assert!(
                !required,
                "{test}: LIGHTTRACK_REQUIRE_TEST_DATABASE=1 but LIGHTTRACK_TEST_DATABASE_URL is \
                 unset or empty - a required Postgres check refuses to pass without a database"
            );
            eprintln!("skipping {test}: set LIGHTTRACK_TEST_DATABASE_URL=postgres://... to run");
            None
        }
    }
}
