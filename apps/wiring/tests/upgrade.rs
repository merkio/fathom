//! Data written by the last release opens in this version with nothing lost.
//!
//! `fixtures/v0.2.0.sqlite` was written by the code of the tag `v0.2.0` (schema version 2)
//! through its own use cases: two connections, their query history, two saved queries, the
//! explorer's choice of what to show, two storage connections (their keys went to the secret
//! store, not to the file), and the layout, AI and inline-suggestion settings.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::Arc;
use std::time::Duration;

use application::ports::{SettingsRepository, SystemClock};
use application::registry::{DestinationRegistry, DriverRegistry, LlmRegistry};
use application::usecases::{
    ExecuteOptions, Ports, StorageConnections, ThemePreference, UiPrefs, UseCases, WindowLayout,
};
use backend_local::Backend;
use client_core::{Command, Event};
use domain::{ConnectionId, ConnectionProfile};
use storage_sqlite::SqliteStore;
use test_support::InMemorySecrets;

const FIXTURE: &[u8] = include_bytes!("fixtures/v0.2.0.sqlite");

fn open(path: &std::path::Path) -> (Arc<SqliteStore>, Arc<UseCases>) {
    let store = Arc::new(SqliteStore::open(path).expect("the old file opens"));
    let secrets = Arc::new(InMemorySecrets::default());
    let storage = Arc::new(StorageConnections::new(
        store.clone(),
        secrets.clone(),
        vec![
            Box::new(export_local::FolderFactory::local()),
            Box::new(export_s3::S3Factory),
        ],
        vec!["local".into(), "s3".into()],
        DestinationRegistry::new(),
    ));
    let use_cases = UseCases::new(
        Ports {
            connections: store.clone(),
            history: store.clone(),
            settings: store.clone(),
            saved_queries: store.clone(),
            secrets,
            clock: Arc::new(SystemClock),
            drivers: Arc::new(DriverRegistry::new()),
            providers: Arc::new(LlmRegistry::new()),
        },
        ExecuteOptions::default(),
    )
    .with_backups(wiring::backup_engines(&Default::default()), store.clone())
    .with_destinations(storage);
    (store, Arc::new(use_cases))
}

fn id(n: char) -> ConnectionId {
    let text = format!(
        "{0}{0}{0}{0}{0}{0}{0}{0}-{0}{0}{0}{0}-4{0}{0}{0}-8{0}{0}{0}-{1}",
        n,
        n.to_string().repeat(12)
    );
    ConnectionId(text.parse().unwrap())
}

struct App {
    backend: Backend,
    events: std::sync::mpsc::Receiver<Event>,
}

impl App {
    fn ask(&self, command: Command) -> Event {
        self.backend.send(command);
        self.events
            .recv_timeout(Duration::from_secs(30))
            .expect("an answer")
    }
}

#[test]
fn everything_the_last_release_stored_is_there() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("fathom.sqlite");
    std::fs::write(&path, FIXTURE).unwrap();
    let (store, use_cases) = open(&path);
    let layout = futures::executor::block_on(use_cases.window_layout.load()).unwrap();
    assert_eq!(
        layout,
        WindowLayout::default(),
        "a new setting: the defaults"
    );
    let (backend, events) = Backend::spawn(use_cases, || {});
    let app = App { backend, events };
    let (warehouse, notes) = (id('1'), id('2'));

    let Event::Connections(Ok(mut connections)) = app.ask(Command::LoadConnections) else {
        panic!("connections");
    };
    connections.sort_by_key(|c: &ConnectionProfile| c.name.clone());
    let [sqlite, postgres] = connections.as_slice() else {
        panic!("{connections:?}");
    };
    assert_eq!((sqlite.id, sqlite.name.as_str()), (notes, "Notes"));
    assert_eq!(sqlite.database.as_deref(), Some("notes.db"));
    assert_eq!(
        (postgres.id, postgres.name.as_str()),
        (warehouse, "Warehouse")
    );
    assert_eq!(
        (
            postgres.host.as_str(),
            postgres.port,
            postgres.username.as_str()
        ),
        ("127.0.0.1", Some(15432), "postgres")
    );
    assert_eq!(postgres.database.as_deref(), Some("shop"));
    assert!(postgres.read_only() && !postgres.declared());
    assert_eq!(
        postgres.options.get("sslmode").map(String::as_str),
        Some("disable")
    );
    // The keychain entry is named as before, so the stored password is still found.
    assert_eq!(
        postgres.secret_ref.as_ref().map(|r| r.as_str()),
        Some("connection/11111111-1111-4111-8111-111111111111")
    );

    for (connection, expected) in [
        (
            warehouse,
            [
                ("SELECT nope FROM customers", false),
                ("SELECT * FROM customers ORDER BY id", true),
            ],
        ),
        (
            notes,
            [
                ("SELECT * FROM note", true),
                (
                    "CREATE TABLE IF NOT EXISTS note (id integer primary key, body text)",
                    true,
                ),
            ],
        ),
    ] {
        let Event::History {
            result: Ok(history),
            ..
        } = app.ask(Command::LoadHistory(connection))
        else {
            panic!("history");
        };
        let found: Vec<_> = history
            .iter()
            .map(|h| (h.text.as_str(), h.succeeded))
            .collect();
        assert_eq!(found, expected, "newest first");
    }

    let Event::SavedQueries(Ok(mut saved)) = app.ask(Command::LoadSavedQueries) else {
        panic!("saved queries");
    };
    saved.sort_by_key(|q| q.name.clone());
    let saved: Vec<_> = saved
        .iter()
        .map(|q| (q.name.as_str(), q.text.as_str(), q.connection))
        .collect();
    assert_eq!(
        saved,
        [
            (
                "All customers",
                "SELECT * FROM customers\nORDER BY id",
                Some(warehouse)
            ),
            ("Anywhere", "SELECT 1", None),
        ]
    );

    // v0.2.0 kept schema names (the presenter shows everything where they are not databases)
    // and an empty choice as such.
    for (connection, expected) in [(warehouse, vec!["public".to_owned()]), (notes, Vec::new())] {
        let Event::Visibility { result, .. } = app.ask(Command::LoadVisibility(connection)) else {
            panic!("visibility");
        };
        assert_eq!(result, Ok(Some(expected)));
    }
    let Event::Tabs { result, .. } = app.ask(Command::LoadTabs(warehouse)) else {
        panic!("tabs");
    };
    assert!(format!("{result:?}").starts_with("Ok"), "{result:?}");

    let Event::Destinations {
        items, problems, ..
    } = app.ask(Command::LoadDestinations)
    else {
        panic!("destinations");
    };
    let mut names: Vec<_> = items.iter().map(|d| d.name.as_str()).collect();
    names.sort_unstable();
    // The S3 keys are in the secret store, which this test does not have: with them the
    // connection is as before.
    assert!(names.contains(&"Reports folder"), "{names:?} {problems:?}");
    let stored = futures::executor::block_on(store.get("storage.connections"))
        .unwrap()
        .unwrap();
    for part in [
        "\"Archive\"",
        "\"old/\"",
        "secret_access_key",
        "/tmp/fathom-reports",
    ] {
        assert!(stored.contains(part), "{stored}");
    }

    let Event::UiPrefs(Ok(prefs)) = app.ask(Command::LoadUiPrefs) else {
        panic!("preferences");
    };
    assert_eq!(
        prefs,
        UiPrefs {
            theme: ThemePreference::Dark,
            explorer: true,
            results: false,
            side_panel: true,
            // Settings v0.2.0 did not have.
            all_databases: false,
            table_aliases: true,
            diagnostics: true,
        }
    );
    let Event::AiSettings(Ok(ai)) = app.ask(Command::LoadAiSettings) else {
        panic!("AI settings");
    };
    assert_eq!(ai.model.as_ref().map(|m| m.as_str()), Some("qwen3:8b"));
    let Event::InlineSettings(Ok(inline)) = app.ask(Command::LoadInlineSettings) else {
        panic!("inline settings");
    };
    assert!(!inline.enabled);
    assert_eq!(inline.model.as_ref().map(|m| m.as_str()), Some("qwen3:1b"));
    let Event::BackupHistory(Ok(backups)) = app.ask(Command::LoadBackupHistory) else {
        panic!("backup history");
    };
    assert!(backups.is_empty());

    // Upgraded in place, once: opening again changes nothing.
    drop(app);
    let upgraded = std::fs::read(&path).unwrap();
    assert_ne!(upgraded, FIXTURE);
    open(&path);
    assert_eq!(std::fs::read(&path).unwrap(), upgraded);
}
