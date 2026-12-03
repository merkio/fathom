#![allow(dead_code, clippy::expect_used)]
//! Shared helpers for the integration tests.
//!
//! Enable the `containers` feature to start a server through Docker
//! (`FATHOM_TEST_IMAGE_TAG` selects the version), or point the tests at one through the HTTP
//! interface:
//! `FATHOM_TEST_CLICKHOUSE_HOST` (required), `_PORT` (8123), `_USER` (default), `_PASSWORD`
//! (empty) and `_DB` (default). The user needs rights to create tables and to `KILL QUERY`.

use domain::{ConnectionProfile, DriverKind};
use secrecy::SecretString;

pub struct Server {
    pub host: String,
    pub port: u16,
    pub user: String,
    pub password: String,
    pub database: String,
    #[cfg(feature = "containers")]
    _container: Option<Box<dyn std::any::Any>>,
}

pub async fn server() -> Server {
    let Ok(host) = std::env::var("FATHOM_TEST_CLICKHOUSE_HOST") else {
        return started().await;
    };
    let var = |k: &str, d: &str| std::env::var(k).unwrap_or_else(|_| d.to_owned());
    Server {
        host,
        port: var("FATHOM_TEST_CLICKHOUSE_PORT", "8123")
            .parse()
            .unwrap_or(8123),
        user: var("FATHOM_TEST_CLICKHOUSE_USER", "default"),
        password: var("FATHOM_TEST_CLICKHOUSE_PASSWORD", ""),
        database: var("FATHOM_TEST_CLICKHOUSE_DB", "default"),
        #[cfg(feature = "containers")]
        _container: None,
    }
}

#[cfg(feature = "containers")]
async fn started() -> Server {
    use testcontainers_modules::clickhouse::ClickHouse;
    use testcontainers_modules::testcontainers::ImageExt;
    use testcontainers_modules::testcontainers::runners::AsyncRunner;
    // `FATHOM_TEST_IMAGE_TAG` picks the server version (CI runs a matrix).
    let tag = std::env::var("FATHOM_TEST_IMAGE_TAG").unwrap_or_else(|_| "latest".into());
    // The tests need rights for `KILL QUERY`, which the image grants with access management on.
    let container = ClickHouse::default()
        .with_tag(tag)
        .with_env_var("CLICKHOUSE_PASSWORD", "test")
        .with_env_var("CLICKHOUSE_DEFAULT_ACCESS_MANAGEMENT", "1")
        .start()
        .await
        .expect("start clickhouse container");
    let port = container
        .get_host_port_ipv4(8123)
        .await
        .expect("mapped port");
    Server {
        host: "127.0.0.1".into(),
        port,
        user: "default".into(),
        password: "test".into(),
        database: "default".into(),
        _container: Some(Box::new(container)),
    }
}

#[cfg(not(feature = "containers"))]
async fn started() -> Server {
    panic!("set FATHOM_TEST_CLICKHOUSE_HOST (and friends) or enable the `containers` feature");
}

pub fn profile_for(s: &Server) -> (ConnectionProfile, SecretString) {
    let mut profile =
        ConnectionProfile::new("integration", DriverKind::new("clickhouse"), s.host.clone());
    profile.port = Some(s.port);
    profile.username = s.user.clone();
    profile.database = Some(s.database.clone());
    (profile, SecretString::from(s.password.clone()))
}
