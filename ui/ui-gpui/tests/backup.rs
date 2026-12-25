//! Backing up, restoring and the history of backups.
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod common;

use application::ports::BackupRecord;
use application::usecases::{
    BackupDone, BackupEntry, BackupList, BackupOptions, RestoreCheck, RestoreDone, RestoreMode,
    RestorePhase, RestoreRequest,
};
use client_core::presenter::{BACKUP_NOT_ENCRYPTED, Dialog, RESTORE_WARNING};
use client_core::{BackupOutcome, Command, Event, JobId, RestoreOutcome};
use common::{Harness, Server, destinations};
use domain::{BackupCapabilities, BackupContent, DumpFormat, Manifest, TableName};
use gpui_kit::TestAppContext;

fn options() -> BackupOptions {
    BackupOptions {
        capabilities: BackupCapabilities {
            contents: BackupContent::ALL.to_vec(),
            choose_tables: true,
            formats: vec![
                DumpFormat::new("custom", "Custom", "dump", false),
                DumpFormat::new("plain", "Plain SQL", "dump.sql", true),
            ],
            restore_owners: true,
            notes: vec!["Roles are not part of a backup.".into()],
        },
        tables: vec![
            TableName {
                schema: "public".into(),
                name: "customers".into(),
            },
            TableName {
                schema: "public".into(),
                name: "orders".into(),
            },
        ],
    }
}

fn manifest() -> Manifest {
    Manifest {
        format_version: 1,
        engine: "postgres".into(),
        server_version: "18".into(),
        tool_version: None,
        fathom_version: "0".into(),
        database: "shop".into(),
        content: BackupContent::Full,
        tables: Vec::new(),
        created_at: "2026-01-01T00:00:00Z".into(),
        dump_format: "custom".into(),
        data_file: "dump".into(),
        size: 1500,
        sha256: String::new(),
        properties: Default::default(),
        warnings: Vec::new(),
    }
}

const ENTRY: &str = "2026-01-01T00:00:00Z   shop   postgres 18   Schema and data   1.5 KB";

/// The backup dialog of the connected server, with its options answered.
fn backup_dialog(h: &mut Harness<'_>) -> Server {
    let server = h.connected();
    h.event(destinations());
    h.press_on("Actions for Warehouse");
    h.press_on("Back up...");
    assert_eq!(h.dialog(), Some(Dialog::Backup));
    let sent = h.asked();
    assert!(
        matches!(sent.as_slice(), [Command::LoadBackupOptions { database, .. }] if database == "shop"),
        "{sent:?}"
    );
    h.event(Event::BackupOptions {
        connection: server.id,
        database: "shop".into(),
        result: Ok(options()),
    });
    server
}

fn started_backup(h: &mut Harness<'_>) -> (JobId, application::usecases::BackupRequest) {
    let sent = h.asked();
    match sent.as_slice() {
        [Command::StartBackup { job, request }] => (*job, request.clone()),
        _ => panic!("{sent:?}"),
    }
}

#[gpui_kit::test]
fn a_backup_says_it_is_not_encrypted_and_runs_as_a_job(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    backup_dialog(&mut h);
    assert!(h.shows(BACKUP_NOT_ENCRYPTED));
    assert!(h.shows("Roles are not part of a backup."));
    assert!(h.sent().is_empty(), "nothing starts by itself");
    h.press_on("Schema only");
    h.press_on("Plain SQL");
    h.press_on("Only chosen tables");
    h.press_on("public.orders");
    h.press_on("Folder path");
    h.type_text("nightly");
    h.click("start-backup");
    let (job, request) = started_backup(&mut h);
    assert_eq!(
        (
            request.database.as_str(),
            request.destination.as_str(),
            request.folder.as_str(),
            request.format.as_str()
        ),
        ("shop", "Archive", "nightly", "plain")
    );
    assert_eq!(request.content, BackupContent::SchemaOnly);
    assert_eq!(request.tables.len(), 1);
    assert_eq!(request.tables[0].name, "orders");

    // The jobs are shown.
    assert_eq!(h.dialog(), Some(Dialog::Jobs));
    h.event(Event::JobRunning { job });
    h.event(Event::JobProgress {
        job,
        phase: None,
        bytes: 2000,
        total: None,
    });
    assert!(h.shows("Backup of shop to Archive: 2.0 KB written"));
    h.event(Event::BackupFinished {
        job,
        outcome: BackupOutcome::Done(BackupDone {
            path: "nightly/x".into(),
            location: "s3://archive/nightly/x".into(),
            size: 2000,
            warnings: Vec::new(),
        }),
    });
    assert!(h.shows("Backup of shop to Archive: Backed up: 2.0 KB - s3://archive/nightly/x"));
}

#[gpui_kit::test]
fn a_cancelled_backup_says_so(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    backup_dialog(&mut h);
    h.click("start-backup");
    let (job, _) = started_backup(&mut h);
    h.press_on("Cancel Backup of shop");
    assert!(matches!(
        h.asked().as_slice(),
        [Command::CancelExport(j)] if *j == job
    ));
    h.event(Event::BackupFinished {
        job,
        outcome: BackupOutcome::Cancelled,
    });
    assert!(h.shows("Backup of shop to Archive: Cancelled; no file was written"));
    assert!(h.shows("Backup of `shop` cancelled"));
}

/// The restore dialog, listed, with the backup chosen.
fn restore_dialog(h: &mut Harness<'_>) -> Server {
    let server = h.connected();
    h.event(destinations());
    h.press_on("Actions for Warehouse");
    h.press_on("Restore a backup...");
    assert_eq!(h.dialog(), Some(Dialog::Restore));
    assert!(matches!(
        h.asked().as_slice(),
        [Command::ListBackups(d)] if d == "Archive"
    ));
    h.event(Event::Backups {
        destination: "Archive".into(),
        result: Ok(BackupList {
            entries: vec![BackupEntry {
                path: "warehouse/shop/x".into(),
                manifest: Ok(manifest()),
            }],
            truncated: false,
        }),
    });
    assert!(h.shows(RESTORE_WARNING));
    h.press_on(ENTRY);
    server
}

fn checked(h: &mut Harness<'_>) -> RestoreRequest {
    h.click("review-restore");
    let sent = h.asked();
    let [Command::CheckRestore(request)] = sent.as_slice() else {
        panic!("{sent:?}");
    };
    request.clone()
}

#[gpui_kit::test]
fn overwriting_a_database_needs_its_name_typed(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    restore_dialog(&mut h);
    h.press_on("An existing database");
    h.press_on("Database name");
    h.key("ctrl-a");
    h.type_text("shop");
    let request = checked(&mut h);
    assert_eq!(request.mode, RestoreMode::Existing);
    assert_eq!(request.database, "shop");
    h.event(Event::RestoreChecked {
        request,
        result: Ok(Box::new(RestoreCheck {
            manifest: manifest(),
            confirm: Some("shop".into()),
            refusal: None,
            warnings: vec!["`shop` has 2 tables.".into()],
            can_restore_owners: true,
        })),
    });
    assert!(h.shows("`shop` has 2 tables."));
    assert!(h.sent().is_empty(), "a review changes nothing");

    // Neither the button nor Enter restores without the name.
    h.click("start-restore");
    h.press_on("Type `shop` to go on:");
    h.type_text("sho");
    h.click("start-restore");
    h.press_on("Type `shop` to go on:");
    h.key("enter");
    assert!(h.asked().is_empty());

    h.type_text("p");
    h.press_on("Also restore owners and privileges");
    h.click("start-restore");
    let sent = h.asked();
    let [Command::StartRestore { job, request }] = sent.as_slice() else {
        panic!("{sent:?}");
    };
    assert_eq!(request.confirmation.as_deref(), Some("shop"));
    assert!(request.owners);
    let (job, connection) = (*job, request.connection);
    h.event(Event::JobRunning { job });
    h.event(Event::JobProgress {
        job,
        phase: Some(RestorePhase::Restoring),
        bytes: 500,
        total: Some(1500),
    });
    h.event(Event::RestoreFinished {
        job,
        connection,
        database: "shop".into(),
        outcome: RestoreOutcome::Done(RestoreDone {
            warnings: Vec::new(),
        }),
    });
    assert_eq!(h.dialog(), None);
    assert!(h.shows("Restored into `shop`"));
}

#[gpui_kit::test]
fn a_refused_restore_offers_nothing_to_press(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    restore_dialog(&mut h);
    // A new database is suggested, under a name the server does not have.
    let request = checked(&mut h);
    assert_eq!(request.database, "shop_restored");
    h.event(Event::RestoreChecked {
        request,
        result: Ok(Box::new(RestoreCheck {
            manifest: manifest(),
            confirm: None,
            refusal: Some("The connection is read-only.".into()),
            warnings: Vec::new(),
            can_restore_owners: false,
        })),
    });
    assert!(h.shows("The connection is read-only."));
    h.click("start-restore");
    assert!(h.asked().is_empty());
}

#[gpui_kit::test]
fn a_backup_is_deleted_only_after_the_question(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    restore_dialog(&mut h);
    h.click("delete-backup");
    assert!(h.shows("Delete this backup? Its manifest and data file are removed."));
    h.key("escape");
    assert_eq!(h.dialog(), Some(Dialog::Restore));
    assert!(h.asked().is_empty());
    h.click("delete-backup");
    h.click("confirm-delete-backup");
    assert!(matches!(
        h.asked().as_slice(),
        [Command::DeleteBackup { path, .. }] if path == "warehouse/shop/x"
    ));
}

#[gpui_kit::test]
fn the_history_lists_what_was_made_here(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    let server = h.connected();
    h.click("open-palette");
    h.type_text("backup history");
    h.key("enter");
    assert_eq!(h.dialog(), Some(Dialog::BackupHistory));
    assert!(matches!(
        h.asked().as_slice(),
        [.., Command::LoadBackupHistory]
    ));
    let record = |error: Option<&str>| BackupRecord {
        connection_id: server.id,
        database: "shop".into(),
        engine: "postgres".into(),
        destination: "Archive".into(),
        path: "warehouse/shop/x".into(),
        content: BackupContent::Full,
        started_at: std::time::SystemTime::now(),
        size: 1500,
        error: error.map(str::to_owned),
    };
    h.event(Event::BackupHistory(Ok(vec![
        record(None),
        record(Some("pg_dump is missing")),
    ])));
    assert!(h.shows("Warehouse / shop   just now"));
    assert!(h.shows("Schema and data, 1.5 KB to Archive: warehouse/shop/x"));
    assert!(h.shows("Failed: pg_dump is missing"));
    h.click("close-history");
    assert_eq!(h.dialog(), None);
}
