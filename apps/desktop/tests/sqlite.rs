//! The whole application: the GPUI window over the real backend, the SQLite driver and the
//! SQLite store, in a headless window.
#![allow(clippy::expect_used, clippy::unwrap_used)]

use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use application::ports::SystemClock;
use application::export::Encoders;
use application::registry::{BackupRegistry, DestinationRegistry, DriverRegistry, LlmRegistry};
use application::usecases::{ExecuteOptions, Ports, StorageConnections, UseCases};
use client_core::{Keymap, Presenter};
use domain::{ConnectionProfile, DriverKind, QueryRequest};
use gpui_kit::test::{ElementSnapshot, TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{AnyWindowHandle, AppContext as _, Entity, TestAppContext};
use ui_gpui::{Setup, Workbench};

/// The use cases on a data directory, as the shell wires them.
fn use_cases(data: &Path) -> Arc<UseCases> {
    let store = Arc::new(
        storage_sqlite::SqliteStore::open(data.join("fathom.sqlite")).expect("app database"),
    );
    let mut drivers = DriverRegistry::new();
    drivers.register(Arc::new(db_sqlite::SqliteDriver::new()));
    let secrets = Arc::new(secrets_memory::MemorySecretStore::new());
    // As `wiring` registers them: a folder to export and back up to, Parquet, SQLite's backup.
    let storage = Arc::new(StorageConnections::new(
        store.clone(),
        secrets.clone(),
        vec![Box::new(export_local::FolderFactory::local())],
        vec!["local".into()],
        DestinationRegistry::new(),
    ));
    let mut encoders = Encoders::new();
    encoders.register(Arc::new(export_parquet::ParquetEncoder));
    let mut backups = BackupRegistry::new();
    backups.register(Arc::new(db_sqlite::SqliteBackup::new()));
    let use_cases = UseCases::new(
        Ports {
            connections: store.clone(),
            history: store.clone(),
            secrets,
            clock: Arc::new(SystemClock),
            drivers: Arc::new(drivers),
            providers: Arc::new(LlmRegistry::new()),
            settings: store.clone(),
            saved_queries: store.clone(),
        },
        ExecuteOptions::default(),
    )
    .with_encoders(encoders)
    .with_backups(backups, store)
    .with_destinations(storage);
    Arc::new(use_cases)
}

struct App {
    window: AnyWindowHandle,
    workbench: Entity<Workbench>,
}

fn start(cx: &mut TestAppContext, data: &Path) -> App {
    // The backend answers from threads of its own, which the test waits for.
    cx.executor().allow_parking();
    let use_cases = use_cases(data);
    let layout = futures::executor::block_on(use_cases.window_layout.load()).expect("layout");
    let store = use_cases.clone();
    let opening = cx.update(|cx| {
        ui_gpui::init(cx);
        ui_gpui::open(
            Setup {
                connect: Box::new(move |notify| {
                    desktop::connect(use_cases, Keymap::default(), notify)
                }),
                layout,
                save_layout: Rc::new(move |layout| {
                    futures::executor::block_on(store.window_layout.save(layout)).expect("saved");
                }),
            },
            cx,
        )
    });
    let (window, workbench) = cx
        .foreground_executor()
        .block_test(opening)
        .expect("the window opens");
    App { window, workbench }
}

impl App {
    fn draw(&self, cx: &mut TestAppContext) {
        cx.run_until_parked();
        cx.update_window(self.window, |_, window, cx| window.render_frame(cx))
            .expect("window");
        cx.run_until_parked();
    }

    fn presenter<R>(&self, cx: &mut TestAppContext, f: impl FnOnce(&Presenter) -> R) -> R {
        cx.update(|cx| f(self.workbench.read(cx).model().read(cx).presenter()))
    }

    fn labels(&self, cx: &mut TestAppContext) -> Vec<String> {
        cx.update_window(self.window, |_, window, _| {
            window
                .elements()
                .into_iter()
                .filter(ElementSnapshot::visible)
                .filter_map(|e| e.label().map(str::to_owned))
                .collect()
        })
        .expect("window")
    }

    /// Draws until something is on screen.
    fn wait_for(&self, cx: &mut TestAppContext, label: &str) {
        self.wait_until(cx, label, |l| l == label);
    }

    /// The same for a label of which only the start is known: it ends in how long the
    /// statement took.
    fn wait_for_start(&self, cx: &mut TestAppContext, start: &str) {
        self.wait_until(cx, start, |l| l.starts_with(start));
    }

    fn wait_until(&self, cx: &mut TestAppContext, what: &str, is_it: impl Fn(&str) -> bool) {
        let start = Instant::now();
        loop {
            self.draw(cx);
            if self.labels(cx).iter().any(|l| is_it(l)) {
                return;
            }
            assert!(
                start.elapsed() < Duration::from_secs(20),
                "`{what}` never showed: {:#?}",
                self.labels(cx)
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn click(&self, cx: &mut TestAppContext, label: &str) {
        self.wait_for(cx, label);
        cx.update_window(self.window, |_, window, cx| {
            let at = window.find_all_by_label(label)[0].bounds().center();
            window.drag(at, at, cx);
        })
        .expect("window");
        self.draw(cx);
    }

    /// Clicks the button with this id, where its label is also a button behind the dialog.
    fn press(&self, cx: &mut TestAppContext, id: &'static str) {
        self.draw(cx);
        cx.update_window(self.window, |_, window, cx| window.click(id, cx))
            .expect("window");
        self.draw(cx);
    }

    fn key(&self, cx: &mut TestAppContext, key: &str) {
        cx.update_window(self.window, |_, window, cx| window.press(key, cx))
            .expect("window");
        self.draw(cx);
    }

    fn type_text(&self, cx: &mut TestAppContext, text: &str) {
        for c in text.chars() {
            let c = c.to_string();
            cx.update_window(self.window, |_, window, cx| window.input(&c, cx))
                .expect("window");
            self.draw(cx);
        }
    }

    /// Replaces the editor's text and runs it.
    fn run(&self, cx: &mut TestAppContext, sql: &str) {
        self.click(cx, "SQL editor");
        self.key(cx, "ctrl-a");
        self.type_text(cx, sql);
        self.key(cx, "escape");
        self.key(cx, "ctrl-enter");
    }

    fn close(&self, cx: &mut TestAppContext) {
        cx.update(|cx| {
            let model = self.workbench.read(cx).model().clone();
            model.update(cx, |m, _| m.close());
        });
        cx.update_window(self.window, |_, window, _| window.remove_window())
            .expect("window");
        cx.run_until_parked();
    }
}

#[gpui_kit::test]
fn a_database_is_created_queried_edited_and_found_again(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().expect("data directory");
    let mut profile = ConnectionProfile::new("Notes", DriverKind::new("sqlite"), "local");
    profile.database = Some(dir.path().join("notes.db").display().to_string());
    profile.options.insert("create".into(), "true".into());
    futures::executor::block_on(use_cases(dir.path()).save_connection.execute(profile, None))
        .expect("saved connection");

    let app = start(cx, dir.path());
    app.click(cx, "Notes, sqlite \u{00B7} Disconnected");
    app.wait_for(cx, "Connected to `Notes`");
    app.run(cx, "create table notes (id integer primary key, body text)");
    app.wait_for_start(cx, "0 row(s) affected in ");
    app.run(cx, "insert into notes (body) values ('first'), ('second')");
    // The schema is loaded again after the DDL, so the table is listed.
    app.wait_for(cx, "Tables, 1");
    app.run(cx, "select * from notes");
    app.wait_for(cx, "first");

    // Edit a cell, review, apply; the grid then shows what the database has.
    app.click(cx, "second");
    app.key(cx, "f2");
    app.key(cx, "ctrl-a");
    app.type_text(cx, "changed");
    app.key(cx, "enter");
    app.wait_for(cx, "changed, changed, not applied");
    app.key(cx, "ctrl-shift-enter");
    app.click(cx, "Apply 1 change");
    app.wait_for(cx, "Applied 1 change(s) in one transaction");
    app.wait_for(cx, "changed");
    app.click(cx, "Theme: follows the system (click to change)");
    app.close(cx);

    // A second start on the same data: the connection, the tab with its text and the theme
    // are back, and nothing has run.
    let app = start(cx, dir.path());
    app.click(cx, "Notes, sqlite \u{00B7} Disconnected");
    app.wait_for(cx, "Connected to `Notes`");
    let start = Instant::now();
    while app.presenter(cx, |p| p.selected_tab().map(|t| t.text.clone()))
        != Some("select * from notes".to_owned())
    {
        assert!(
            start.elapsed() < Duration::from_secs(20),
            "tab not restored"
        );
        std::thread::sleep(Duration::from_millis(10));
        app.draw(cx);
    }
    app.wait_for(cx, "Run a query to see results");
    app.wait_for(cx, "Theme: light (click to change)");
    app.key(cx, "ctrl-enter");
    app.wait_for(cx, "changed");
    app.close(cx);
}

/// Every row of a table as a database file holds it, read with the driver itself.
fn rows_of(file: &Path, sql: &str) -> Vec<Vec<domain::Value>> {
    use application::ports::DatabaseDriver as _;
    let mut profile = ConnectionProfile::new("check", DriverKind::new("sqlite"), "local");
    profile.database = Some(file.display().to_string());
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime");
    runtime.block_on(async {
        let session = db_sqlite::SqliteDriver::new()
            .connect(&profile, None)
            .await
            .expect("opens");
        let result = session
            .execute(QueryRequest::sql(sql))
            .await
            .expect("reads");
        session.close().await;
        result.rows
    })
}

#[gpui_kit::test]
fn a_table_is_exported_backed_up_to_a_folder_and_restored_into_a_new_file(
    cx: &mut TestAppContext,
) {
    let dir = tempfile::tempdir().expect("data directory");
    let original = dir.path().join("notes.db");
    let restored = dir.path().join("restored.db");
    let vault = dir.path().join("vault");
    std::fs::create_dir(&vault).expect("vault");
    let mut profile = ConnectionProfile::new("Notes", DriverKind::new("sqlite"), "local");
    profile.database = Some(original.display().to_string());
    profile.options.insert("create".into(), "true".into());
    futures::executor::block_on(use_cases(dir.path()).save_connection.execute(profile, None))
        .expect("saved connection");

    let app = start(cx, dir.path());
    app.click(cx, "Notes, sqlite \u{00B7} Disconnected");
    app.wait_for(cx, "Connected to `Notes`");
    app.run(cx, "create table notes (id integer primary key, body text)");
    app.wait_for_start(cx, "0 row(s) affected in ");
    app.run(
        cx,
        "insert into notes (body) values ('first'), ('zwei, \"quoted\"'), (null)",
    );
    app.wait_for(cx, "Tables, 1");
    app.run(cx, "select * from notes");
    app.wait_for(cx, "first");

    // A storage connection to a folder, made in the app.
    app.click(cx, "Storage connections...");
    app.click(cx, "+ Add Local folder");
    app.type_text(cx, "Vault");
    app.click(cx, "Folder");
    app.type_text(cx, &vault.display().to_string());
    app.press(cx, "save-storage");
    app.wait_for(cx, "Test connection");
    app.wait_for(cx, "Saved in this app");
    app.press(cx, "close-storage");

    // Export the result as CSV.
    app.click(cx, "Export...");
    app.click(cx, "File name");
    app.type_text(cx, "notes");
    app.press(cx, "start-export");
    app.wait_for_start(cx, "Exported 3 row(s) to ");
    let csv = std::fs::read_to_string(vault.join("notes.csv")).expect("exported");
    assert_eq!(
        csv.lines().collect::<Vec<_>>(),
        ["id,body", "1,first", "2,\"zwei, \"\"quoted\"\"\"", "3,"]
    );

    // Back the database up.
    app.click(cx, "Actions for Notes");
    app.click(cx, "Back up...");
    let asked = Instant::now();
    while !app.presenter(cx, |p| {
        p.backup_dialog
            .as_ref()
            .is_some_and(|d| matches!(d.options, client_core::presenter::Load::Ready(_)))
    }) {
        assert!(asked.elapsed() < Duration::from_secs(20), "no options");
        std::thread::sleep(Duration::from_millis(10));
        app.draw(cx);
    }
    app.press(cx, "start-backup");
    app.wait_until(cx, "backed up", |l| l.contains(": Backed up: "));
    app.press(cx, "close-jobs");

    // Restore it into a new file.
    app.click(cx, "Actions for Notes");
    app.click(cx, "Restore a backup...");
    app.wait_until(cx, "the backup", |l| l.contains("Schema and data"));
    let entry = app
        .labels(cx)
        .into_iter()
        .find(|l| l.contains("Schema and data"))
        .expect("listed");
    app.click(cx, &entry);
    app.click(cx, "Full path of the database file");
    app.type_text(cx, &restored.display().to_string());
    app.press(cx, "review-restore");
    app.wait_for(cx, "The restore was checked and nothing has changed yet.");
    assert!(!restored.exists(), "a review changes nothing");
    app.press(cx, "start-restore");
    app.wait_until(cx, "restored", |l| l.starts_with("Restored into "));

    // The same tables and the same rows.
    for sql in [
        "select sql from sqlite_master order by name",
        "select * from notes order by id",
    ] {
        assert_eq!(rows_of(&restored, sql), rows_of(&original, sql), "{sql}");
    }
    assert_eq!(rows_of(&restored, "select * from notes").len(), 3);
    app.close(cx);
}
