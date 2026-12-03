//! Crosses integrations (SQLite repositories + secret store) through a use case, so it lives in
//! the composition root's tests rather than in either integration.

use std::sync::Arc;

use application::ports::SecretStore;
use application::usecases::SaveConnection;
use domain::{ConnectionProfile, DriverKind};
use futures::executor::block_on;
use secrecy::{ExposeSecret, SecretString};
use secrets_memory::MemorySecretStore;
use storage_sqlite::SqliteStore;

fn profile(name: &str) -> ConnectionProfile {
    let mut p = ConnectionProfile::new(name, DriverKind::new("postgres"), "db.local");
    p.port = Some(5432);
    p.database = Some("app".into());
    p.username = "alice".into();
    p
}

/// M2 acceptance: no password appears in the SQLite file (including its WAL/journal siblings).
#[test]
fn no_password_is_written_to_the_sqlite_file() {
    const PASSWORD: &str = "correct-horse-battery-staple-7f3a";
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("fathom.sqlite");
    let store = Arc::new(SqliteStore::open(&path).expect("open"));
    let secrets = Arc::new(MemorySecretStore::new());

    let save = SaveConnection::new(store.clone(), secrets.clone());
    let saved =
        block_on(save.execute(profile("db"), Some(SecretString::from(PASSWORD)))).expect("save");
    drop(store);

    let mut scanned = 0;
    for entry in std::fs::read_dir(dir.path()).expect("read dir") {
        let bytes = std::fs::read(entry.expect("entry").path()).expect("read file");
        scanned += 1;
        assert!(
            !bytes
                .windows(PASSWORD.len())
                .any(|w| w == PASSWORD.as_bytes()),
            "password found in database files"
        );
    }
    assert!(scanned >= 1);
    // The secret is retrievable only through the secret store.
    let key = saved.secret_ref.expect("secret ref set");
    let stored = block_on(secrets.get(&key)).expect("get").expect("present");
    assert_eq!(stored.expose_secret(), PASSWORD);
}
