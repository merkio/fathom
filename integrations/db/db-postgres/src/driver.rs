use std::time::Duration;

use async_trait::async_trait;
use domain::{ConnectionProfile, Dialect, DriverKind};
use ports::{DatabaseDriver, DbError, DbSession};
use secrecy::{ExposeSecret, SecretString};
use sqlx::ConnectOptions;
use sqlx::postgres::{PgConnectOptions, PgConnection, PgSslMode};

use crate::dialect::POSTGRES_DIALECT;
use crate::errors::map_connect_error;
use crate::session::PostgresSession;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, Default, Clone, Copy)]
pub struct PostgresDriver;

impl PostgresDriver {
    pub fn new() -> Self {
        Self
    }
}

fn ssl_mode(profile: &ConnectionProfile) -> Result<PgSslMode, DbError> {
    match profile.options.get("sslmode").map(String::as_str) {
        None | Some("prefer") => Ok(PgSslMode::Prefer),
        Some("disable") => Ok(PgSslMode::Disable),
        Some("allow") => Ok(PgSslMode::Allow),
        Some("require") => Ok(PgSslMode::Require),
        Some("verify-ca") => Ok(PgSslMode::VerifyCa),
        Some("verify-full") => Ok(PgSslMode::VerifyFull),
        Some(other) => Err(DbError::Unsupported(format!("sslmode `{other}`"))),
    }
}

/// A path option that must point at an existing file; absent or blank means "not set".
fn file_option(
    profile: &ConnectionProfile,
    key: &str,
    what: &str,
) -> Result<Option<std::path::PathBuf>, DbError> {
    let Some(value) = profile
        .options
        .get(key)
        .map(|v| v.trim())
        .filter(|v| !v.is_empty())
    else {
        return Ok(None);
    };
    let path = std::path::PathBuf::from(value);
    if path.is_file() {
        Ok(Some(path))
    } else {
        Err(DbError::Connection(format!(
            "The {what} file was not found: {value}"
        )))
    }
}

pub(crate) fn options(
    profile: &ConnectionProfile,
    secret: Option<&SecretString>,
) -> Result<PgConnectOptions, DbError> {
    let mut opts = PgConnectOptions::new_without_pgpass()
        .host(&profile.host)
        .port(profile.port.unwrap_or(5432))
        .username(&profile.username)
        .application_name("fathom")
        .ssl_mode(ssl_mode(profile)?);
    if let Some(db) = &profile.database {
        opts = opts.database(db);
    }
    // TLS: a CA to verify the server against, and optionally a client certificate and key.
    if let Some(path) = file_option(profile, "sslrootcert", "CA certificate")? {
        opts = opts.ssl_root_cert(path);
    }
    if let Some(path) = file_option(profile, "sslcert", "client certificate")? {
        opts = opts.ssl_client_cert(path);
    }
    if let Some(path) = file_option(profile, "sslkey", "client key")? {
        opts = opts.ssl_client_key(path);
    }
    if let Some(secret) = secret {
        opts = opts.password(secret.expose_secret());
    }
    // Statement text may contain sensitive literals; do not log it.
    Ok(opts.disable_statement_logging())
}

/// Databases to try when the profile names none and the one named after the user (the server's
/// own default) cannot be used.
const FALLBACK_DATABASES: [&str; 2] = ["postgres", "template1"];
/// SQLSTATE of "database does not exist" and "permission denied for database".
const NO_SUCH_DATABASE: &str = "3D000";
const NO_PRIVILEGE: &str = "42501";

async fn try_open(opts: &PgConnectOptions) -> Result<Result<PgConnection, sqlx::Error>, DbError> {
    tokio::time::timeout(CONNECT_TIMEOUT, opts.connect())
        .await
        .map_err(|_| DbError::Connection("connection timed out".into()))
}

async fn open(opts: &PgConnectOptions) -> Result<PgConnection, DbError> {
    try_open(opts).await?.map_err(map_connect_error)
}

/// The database cannot be used, but the server accepted the user.
fn wrong_database(e: &sqlx::Error) -> bool {
    e.as_database_error()
        .and_then(|d| d.code())
        .is_some_and(|c| c == NO_SUCH_DATABASE || c == NO_PRIVILEGE)
}

/// Opens the first connection of a session and returns the options that worked, so the control
/// connection goes to the same database.
async fn open_first(
    opts: PgConnectOptions,
    named: bool,
) -> Result<(PgConnection, PgConnectOptions), DbError> {
    let first = match try_open(&opts).await? {
        Ok(conn) => return Ok((conn, opts)),
        Err(e) => e,
    };
    if !named && wrong_database(&first) {
        for database in FALLBACK_DATABASES {
            let opts = opts.clone().database(database);
            if let Ok(conn) = try_open(&opts).await? {
                return Ok((conn, opts));
            }
        }
    }
    Err(map_connect_error(first))
}

#[async_trait]
impl DatabaseDriver for PostgresDriver {
    fn kind(&self) -> DriverKind {
        DriverKind::new("postgres")
    }

    fn dialect(&self) -> Dialect {
        POSTGRES_DIALECT
    }

    async fn connect(
        &self,
        profile: &ConnectionProfile,
        secret: Option<SecretString>,
    ) -> Result<Box<dyn DbSession>, DbError> {
        let opts = options(profile, secret.as_ref())?;
        let (conn, opts) = open_first(opts, profile.database.is_some()).await?;
        // A second connection lets `cancel` reach the server while a statement is running.
        let control = open(&opts).await?;
        Ok(Box::new(PostgresSession::new(conn, control).await?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile(sslmode: Option<&str>) -> ConnectionProfile {
        let mut p = ConnectionProfile::new("p", DriverKind::new("postgres"), "localhost");
        if let Some(m) = sslmode {
            p.options.insert("sslmode".into(), m.into());
        }
        p
    }

    #[test]
    fn sslmode_defaults_to_prefer_and_parses_known_values() {
        assert!(matches!(ssl_mode(&profile(None)), Ok(PgSslMode::Prefer)));
        assert!(matches!(
            ssl_mode(&profile(Some("require"))),
            Ok(PgSslMode::Require)
        ));
        assert!(matches!(
            ssl_mode(&profile(Some("verify-full"))),
            Ok(PgSslMode::VerifyFull)
        ));
    }

    #[test]
    fn unknown_sslmode_is_rejected() {
        assert!(matches!(
            ssl_mode(&profile(Some("bogus"))),
            Err(DbError::Unsupported(_))
        ));
    }

    fn with(options: &[(&str, &str)]) -> ConnectionProfile {
        let mut p = profile(None);
        for (k, v) in options {
            p.options.insert((*k).into(), (*v).into());
        }
        p
    }

    #[test]
    fn tls_file_options_must_point_at_existing_files() {
        for key in ["sslrootcert", "sslcert", "sslkey"] {
            let err = options(&with(&[(key, "/definitely/not/here.pem")]), None).err();
            assert!(
                matches!(&err, Some(DbError::Connection(m)) if m.contains("not found") && m.contains("/definitely/not/here.pem")),
                "{key}: {err:?}"
            );
        }
    }

    #[test]
    fn blank_tls_file_options_are_ignored_and_existing_files_are_accepted() {
        assert!(
            options(
                &with(&[("sslrootcert", "   "), ("sslmode", "require")]),
                None
            )
            .is_ok()
        );
        let file = std::env::current_exe().expect("exe"); // any existing file
        let path = file.display().to_string();
        assert!(
            options(
                &with(&[("sslrootcert", &path), ("sslmode", "verify-full")]),
                None
            )
            .is_ok()
        );
    }

    #[test]
    fn driver_identity() {
        let d = PostgresDriver::new();
        assert_eq!(d.kind().as_str(), "postgres");
        assert_eq!(d.dialect().identifier_quote, '"');
    }
}
