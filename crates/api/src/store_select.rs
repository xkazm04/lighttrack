//! Which store backend a deployment boots against — decided once, from `LIGHTTRACK_DATABASE_URL`
//! and `LIGHTTRACK_DB`, and refused rather than guessed.
//!
//! Until this existed any URL that was not `postgres…`/`firestore…` fell through to SQLite at the
//! default `LIGHTTRACK_DB` path, ignoring the URL entirely: `sqlite://./data/lt.db` (documented in
//! PACKAGING.md) booted against `data/lighttrack.db`, and a `duckdb://` or `bigquery://` URL booted
//! a service that looked configured and stored nothing where the operator expected. A store the
//! operator did not choose is worse than no store, so an unhonoured URL stops the boot.

/// The backend to open, with the location it names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum StoreTarget {
    Sqlite(String),
    Postgres(String),
    Firestore(String),
}

impl StoreTarget {
    /// The short name logged and reported by `/health`.
    pub(crate) fn backend(&self) -> &'static str {
        match self {
            StoreTarget::Sqlite(_) => "sqlite",
            StoreTarget::Postgres(_) => "postgres",
            StoreTarget::Firestore(_) => "firestore",
        }
    }
}

/// Resolve the store from the database URL (if any) and the SQLite path default. The error names
/// only the scheme, never the URL — a URL can carry a password.
pub(crate) fn select(database_url: Option<&str>, default_db: &str) -> Result<StoreTarget, String> {
    let Some(url) = database_url.map(str::trim).filter(|u| !u.is_empty()) else {
        return Ok(StoreTarget::Sqlite(default_db.to_string()));
    };
    if url.starts_with("postgres://") || url.starts_with("postgresql://") {
        return Ok(StoreTarget::Postgres(url.to_string()));
    }
    if url.starts_with("firestore") {
        return Ok(StoreTarget::Firestore(url.to_string()));
    }
    if let Some(path) = url
        .strip_prefix("sqlite://")
        .or_else(|| url.strip_prefix("sqlite:"))
    {
        let (path, query) = path.split_once('?').unwrap_or((path, ""));
        if path.is_empty() {
            return Err("LIGHTTRACK_DATABASE_URL 'sqlite://' names no file path".to_string());
        }
        sqlite_options(query)?;
        return Ok(StoreTarget::Sqlite(path.to_string()));
    }
    let scheme = url.split("://").next().unwrap_or(url);
    let scheme = if scheme.len() == url.len() {
        "<none>"
    } else {
        scheme
    };
    Err(format!(
        "LIGHTTRACK_DATABASE_URL has an unsupported scheme '{scheme}': this build serves \
         postgres:// (or postgresql://), firestore://<project>, and sqlite://<path> (or leave it \
         unset for SQLite at LIGHTTRACK_DB). duckdb and bigquery are not implemented."
    ))
}

/// The query string of a `sqlite://` URL, in the sqlx form (`?mode=rwc`) other tools write.
///
/// It used to stay glued to the path, so `sqlite://lt.db?mode=rwc` asked SQLite for a file named
/// `lt.db?mode=rwc` and failed "unable to open database file". The store always opens read-write
/// and creates a missing file, so `mode=rwc` is exactly what it does and is accepted; any other
/// mode (`ro`, `rw`, `memory`) or parameter would be a promise this store does not keep, and is
/// refused rather than ignored.
fn sqlite_options(query: &str) -> Result<(), String> {
    for pair in query.split('&').filter(|p| !p.is_empty()) {
        match pair.split_once('=') {
            Some(("mode", "rwc")) => {}
            Some(("mode", other)) => {
                return Err(format!(
                    "LIGHTTRACK_DATABASE_URL sqlite mode '{other}' is not supported: the store \
                     always opens read-write and creates the file (mode=rwc)"
                ))
            }
            _ => {
                let key = pair.split('=').next().unwrap_or(pair);
                return Err(format!(
                    "LIGHTTRACK_DATABASE_URL sqlite parameter '{key}' is not supported (only \
                     mode=rwc is)"
                ));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unset_or_blank_is_sqlite_at_the_default_path() {
        assert_eq!(
            select(None, "data/lighttrack.db"),
            Ok(StoreTarget::Sqlite("data/lighttrack.db".into()))
        );
        assert_eq!(
            select(Some("  "), "d.db"),
            Ok(StoreTarget::Sqlite("d.db".into()))
        );
    }

    #[test]
    fn a_sqlite_url_opens_the_path_it_names() {
        assert_eq!(
            select(Some("sqlite://./data/lt.db"), "data/lighttrack.db"),
            Ok(StoreTarget::Sqlite("./data/lt.db".into()))
        );
        assert_eq!(
            select(Some("sqlite:x.db"), "d.db"),
            Ok(StoreTarget::Sqlite("x.db".into()))
        );
        assert!(select(Some("sqlite://"), "d.db").is_err());
    }

    /// The sqlx form every other tool writes: the query string is an option, never part of the path.
    #[test]
    fn a_sqlite_url_with_the_standard_mode_opens_the_bare_path() {
        assert_eq!(
            select(Some("sqlite://data/lt.db?mode=rwc"), "d.db"),
            Ok(StoreTarget::Sqlite("data/lt.db".into()))
        );
        assert_eq!(
            select(Some("sqlite://C:/x/lt.db?"), "d.db"),
            Ok(StoreTarget::Sqlite("C:/x/lt.db".into()))
        );
        for unkept in [
            "sqlite://lt.db?mode=ro",
            "sqlite://lt.db?mode=memory",
            "sqlite://lt.db?cache=shared",
        ] {
            let err = select(Some(unkept), "d.db").unwrap_err();
            assert!(err.contains("not supported"), "{unkept}: {err}");
        }
        assert!(
            select(Some("sqlite://?mode=rwc"), "d.db").is_err(),
            "still no path"
        );
    }

    #[test]
    fn postgres_and_firestore_are_recognised() {
        let pg = select(Some("postgres://u:p@h/db"), "d.db").unwrap();
        assert_eq!(pg.backend(), "postgres");
        let pg2 = select(Some("postgresql://h/db"), "d.db").unwrap();
        assert_eq!(pg2.backend(), "postgres");
        let fs = select(Some("firestore://proj"), "d.db").unwrap();
        assert_eq!(fs.backend(), "firestore");
    }

    #[test]
    fn an_unhonoured_scheme_refuses_and_never_echoes_the_url() {
        for url in [
            "duckdb://./x.duckdb",
            "bigquery://proj/ds",
            "mysql://user:secret@h/db",
            "postgres-ish:nope",
            "just-a-path.db",
        ] {
            let err = select(Some(url), "d.db").unwrap_err();
            assert!(err.contains("unsupported scheme"), "{url}: {err}");
            assert!(!err.contains("secret"), "the URL must not be echoed: {err}");
        }
    }
}
