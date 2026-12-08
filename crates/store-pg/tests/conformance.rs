//! Postgres conformance — runs only when `LIGHTTRACK_TEST_DATABASE_URL` is set (point it at a
//! throwaway/empty database; the suite writes rows). Skips otherwise - unless the job sets
//! `LIGHTTRACK_REQUIRE_TEST_DATABASE=1` (CI's required check does), where a missing URL fails.
//!
//!   LIGHTTRACK_TEST_DATABASE_URL=postgres://postgres:pw@127.0.0.1:5433/lighttrack \
//!     cargo test -p lighttrack-store-pg

mod common;

use lighttrack_store::conformance;
use lighttrack_store_pg::PgStore;

#[test]
fn pg_conformance() {
    let Some(url) = common::database_url("pg_conformance") else {
        return;
    };
    let store = PgStore::connect(&url).expect("connect postgres");
    conformance::run(&store).expect("postgres conformance");
}
