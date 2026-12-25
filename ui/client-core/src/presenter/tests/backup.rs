use application::usecases::{
    BackupDone, BackupEntry, BackupList, BackupOptions, RestoreCheck, RestoreDone, RestoreMode,
};
use domain::{
    BackupCapabilities, BackupContent, DatabaseInfo, DatabaseList, DumpFormat, Manifest, TableName,
};

use super::*;
use crate::bridge::{BackupOutcome, RestoreOutcome};
use crate::presenter::{JobKind, JobState, Load};

/// Connected, with two databases and a system one, and one storage connection.
fn ready() -> (Presenter, ConnectionId) {
    let (mut p, id, session, _) = connected();
    let info = |name: &str, system| DatabaseInfo {
        name: name.into(),
        accessible: true,
        system,
    };
    let dialect = Dialect {
        databases: DatabaseModel::Isolated,
        ..Dialect::ANSI
    };
    p.open[0].dialect = dialect;
    p.handle(Event::Databases {
        session,
        result: Ok(DatabaseList {
            current: Some("shop".into()),
            databases: vec![info("app", false), info("shop", false), info("sys", true)],
        }),
    });
    p.handle(Event::Destinations {
        items: vec![application::registry::DestinationInfo {
            name: "Backups".into(),
            ..Default::default()
        }],
        problems: Vec::new(),
        kinds: Vec::new(),
    });
    p.take_commands();
    (p, id)
}

fn options() -> BackupOptions {
    BackupOptions {
        capabilities: BackupCapabilities {
            contents: BackupContent::ALL.into(),
            choose_tables: true,
            formats: vec![DumpFormat::new("custom", "Custom", "dump", false)],
            restore_owners: false,
            notes: Vec::new(),
        },
        tables: vec![TableName::new("public", "a"), TableName::new("public", "b")],
    }
}

fn answer_options(p: &mut Presenter, id: ConnectionId, database: &str) {
    p.handle(Event::BackupOptions {
        connection: id,
        database: database.into(),
        result: Ok(options()),
    });
}

#[test]
fn the_backup_dialog_starts_one_job_per_ticked_database() {
    let (mut p, id) = ready();
    p.open_backup_dialog(Some(id), None);
    let dialog = p.backup_dialog.as_ref().expect("dialog");
    let names: Vec<&str> = dialog.databases.iter().map(|d| d.0.as_str()).collect();
    assert_eq!(names, ["app", "shop"], "no system databases");
    assert_eq!(dialog.picked(), ["shop"], "the tab's database");
    assert!(matches!(
        p.take_commands().as_slice(),
        [Command::LoadBackupOptions { database, .. }] if database == "shop"
    ));
    p.start_backup();
    assert!(
        p.backup_dialog.as_ref().expect("dialog").error.is_some(),
        "not before the server answered"
    );
    answer_options(&mut p, id, "shop");
    assert_eq!(p.backup_dialog.as_ref().expect("dialog").format, "custom");

    p.toggle_backup_database("app");
    p.start_backup();
    let commands = p.take_commands();
    let started: Vec<&str> = commands
        .iter()
        .filter_map(|c| match c {
            Command::StartBackup { request, .. } => Some(request.database.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(started, ["app", "shop"]);
    assert!(p.backup_dialog.is_none() && p.jobs_open);
    assert_eq!(p.active_jobs(), 2);
    assert!(p.jobs.iter().all(|j| j.kind == JobKind::Backup));

    let job = p.jobs[0].id;
    p.handle(Event::JobRunning { job });
    p.handle(Event::JobProgress {
        job,
        phase: None,
        bytes: 10,
        total: None,
    });
    assert_eq!(
        (p.jobs[0].bytes, &p.jobs[0].state),
        (10, &JobState::Running)
    );
    p.handle(Event::BackupFinished {
        job,
        outcome: BackupOutcome::Done(BackupDone {
            path: "x".into(),
            location: "/x/dump".into(),
            size: 20,
            warnings: vec!["careful".into()],
        }),
    });
    assert_eq!(p.jobs[0].note.as_deref(), Some("careful"));
    assert!(matches!(p.jobs[0].state, JobState::Done(_)));
    p.cancel_job(p.jobs[1].id);
    assert!(matches!(
        p.take_commands().as_slice(),
        [Command::CancelExport(_)]
    ));
}

#[test]
fn chosen_tables_need_one_database_and_at_least_one_table() {
    let (mut p, id) = ready();
    p.open_backup_dialog(Some(id), Some("shop"));
    answer_options(&mut p, id, "shop");
    let dialog = p.backup_dialog.as_mut().expect("dialog");
    assert!(dialog.can_choose_tables());
    dialog.choose_tables = true;
    p.take_commands();
    p.start_backup();
    assert!(p.take_commands().is_empty());
    p.toggle_backup_table(&TableName::new("public", "b"));
    p.start_backup();
    assert!(matches!(
        p.take_commands().as_slice(),
        [Command::StartBackup { request, .. }]
            if request.tables == [TableName::new("public", "b")]
    ));
    p.open_backup_dialog(Some(id), Some("shop"));
    answer_options(&mut p, id, "shop");
    p.toggle_backup_database("app");
    assert!(
        !p.backup_dialog
            .as_ref()
            .expect("dialog")
            .can_choose_tables()
    );
}

fn manifest(database: &str) -> Manifest {
    Manifest {
        format_version: 1,
        engine: "postgres".into(),
        server_version: "18".into(),
        tool_version: None,
        fathom_version: "0".into(),
        database: database.into(),
        content: BackupContent::Full,
        tables: Vec::new(),
        created_at: "2026-01-01T00:00:00Z".into(),
        dump_format: "custom".into(),
        data_file: "dump".into(),
        size: 100,
        sha256: String::new(),
        properties: Default::default(),
        warnings: Vec::new(),
    }
}

/// The restore dialog with one listed backup of `shop` selected.
fn restoring() -> (Presenter, ConnectionId) {
    let (mut p, id) = ready();
    p.open_restore_dialog(Some(id), None);
    assert!(matches!(
        p.take_commands().as_slice(),
        [Command::ListBackups(d)] if d == "Backups"
    ));
    p.handle(Event::Backups {
        destination: "Backups".into(),
        result: Ok(BackupList {
            entries: vec![BackupEntry {
                path: "p".into(),
                manifest: Ok(manifest("shop")),
            }],
            truncated: false,
        }),
    });
    p.select_backup("p");
    (p, id)
}

fn check(p: &mut Presenter, confirm: Option<&str>, refusal: Option<&str>) {
    let commands = p.take_commands();
    let Some(Command::CheckRestore(request)) = commands.into_iter().next() else {
        panic!("no check sent");
    };
    p.handle(Event::RestoreChecked {
        request,
        result: Ok(Box::new(RestoreCheck {
            manifest: manifest("shop"),
            confirm: confirm.map(str::to_owned),
            refusal: refusal.map(str::to_owned),
            warnings: Vec::new(),
            can_restore_owners: true,
        })),
    });
}

#[test]
fn a_restore_suggests_a_free_name_and_starts_only_after_its_review() {
    let (mut p, _) = restoring();
    let dialog = p.restore_dialog.as_ref().expect("dialog");
    assert_eq!(dialog.mode, RestoreMode::NewDatabase);
    assert_eq!(dialog.database, "shop_restored", "`shop` is taken");
    p.start_restore();
    assert!(p.take_commands().is_empty(), "nothing was reviewed");
    p.review_restore();
    check(&mut p, None, None);
    assert!(p.restore_dialog.as_ref().expect("dialog").ready());
    // Changing a field takes the review back.
    p.edit_restore(|d| d.database = "other".into());
    assert!(!p.restore_dialog.as_ref().expect("dialog").ready());
    p.review_restore();
    check(&mut p, None, Some("refused"));
    assert!(!p.restore_dialog.as_ref().expect("dialog").ready());
}

#[test]
fn overwriting_is_sent_only_with_the_name_typed_and_refreshes_the_databases() {
    let (mut p, id) = restoring();
    p.edit_restore(|d| {
        d.mode = RestoreMode::Existing;
        d.database = "shop".into();
    });
    p.review_restore();
    check(&mut p, Some("shop"), None);
    p.restore_dialog.as_mut().expect("dialog").confirmation = "Shop".into();
    p.start_restore();
    assert!(p.take_commands().is_empty());
    p.restore_dialog.as_mut().expect("dialog").confirmation = "shop".into();
    p.start_restore();
    let commands = p.take_commands();
    let [Command::StartRestore { job, request }] = commands.as_slice() else {
        panic!("{commands:?}");
    };
    assert_eq!(request.confirmation.as_deref(), Some("shop"));
    let job = *job;
    p.start_restore();
    assert!(p.take_commands().is_empty(), "already running");

    p.handle(Event::SessionsReopened {
        database: "shop".into(),
        sessions: vec![SessionId(1)],
    });
    p.handle(Event::RestoreFinished {
        job,
        connection: id,
        database: "shop".into(),
        outcome: RestoreOutcome::Done(RestoreDone {
            warnings: Vec::new(),
        }),
    });
    assert!(p.restore_dialog.is_none());
    assert!(matches!(&p.status, Some(Status::Info(m)) if m.contains("reconnected")));
    let commands = p.take_commands();
    assert!(
        commands
            .iter()
            .any(|c| matches!(c, Command::LoadDatabases(_))),
        "{commands:?}"
    );
    assert!(
        commands.iter().any(|c| matches!(c, Command::LoadSchema(_))),
        "{commands:?}"
    );
}

#[test]
fn a_database_made_by_a_restore_joins_the_explorer_choice() {
    let restored = |p: &mut Presenter, id, database: &str| {
        p.take_commands();
        p.handle(Event::RestoreFinished {
            job: crate::bridge::JobId(99),
            connection: id,
            database: database.into(),
            outcome: RestoreOutcome::Done(RestoreDone {
                warnings: Vec::new(),
            }),
        });
        p.take_commands()
            .into_iter()
            .filter_map(|c| match c {
                Command::SaveVisibility { visible, .. } => Some(visible),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let (mut p, id) = ready();
    assert!(
        restored(&mut p, id, "copy").is_empty(),
        "nothing was chosen"
    );

    p.visibility.insert(id, vec!["shop".into()]);
    assert_eq!(restored(&mut p, id, "copy"), [["shop", "copy"]]);
    assert!(p.is_database_visible(id, "copy"));
    // One that was there keeps what was chosen about it.
    assert!(restored(&mut p, id, "app").is_empty());
    assert!(!p.is_database_visible(id, "app"));

    p.visibility.insert(id, Vec::new());
    assert!(
        restored(&mut p, id, "other").is_empty(),
        "hide everything stays"
    );
}

#[test]
fn a_failed_restore_stays_in_the_dialog_with_what_was_left_behind() {
    let (mut p, id) = restoring();
    p.review_restore();
    check(&mut p, None, None);
    p.start_restore();
    let job = p.jobs.last().expect("job").id;
    p.handle(Event::RestoreFinished {
        job,
        connection: id,
        database: "shop_restored".into(),
        outcome: RestoreOutcome::Failed("left behind".into()),
    });
    let dialog = p.restore_dialog.as_ref().expect("dialog");
    assert!(matches!(&dialog.check, Some(Load::Failed(m)) if m == "left behind"));
    assert!(matches!(&p.status, Some(Status::Error(m)) if m == "left behind"));
}

#[test]
fn deleting_a_backup_needs_confirmation() {
    let (mut p, _) = restoring();
    p.confirm_delete_backup();
    assert!(p.take_commands().is_empty());
    p.request_delete_backup();
    p.confirm_delete_backup();
    assert!(matches!(
        p.take_commands().as_slice(),
        [Command::DeleteBackup { path, .. }] if path == "p"
    ));
    p.handle(Event::BackupDeleted {
        destination: "Backups".into(),
        path: "p".into(),
        result: Ok(()),
    });
    assert!(matches!(
        p.take_commands().as_slice(),
        [Command::ListBackups(_)]
    ));
}

#[test]
fn a_session_that_could_not_be_reopened_disconnects_a_server_with_no_other() {
    let (mut p, _) = ready();
    p.handle(Event::SessionClosed(SessionId(1)));
    assert!(p.open.is_empty() && p.tabs.is_empty());
}

#[test]
fn the_palette_opens_the_dialogs_and_the_history() {
    let (mut p, _) = ready();
    p.run_palette(crate::presenter::PaletteAction::BackupDatabases);
    assert!(p.backup_dialog.is_some());
    p.run_palette(crate::presenter::PaletteAction::RestoreBackup);
    assert!(p.restore_dialog.is_some());
    p.take_commands();
    p.run_palette(crate::presenter::PaletteAction::BackupHistory);
    assert!(matches!(
        p.take_commands().as_slice(),
        [Command::LoadBackupHistory]
    ));
    p.handle(Event::BackupHistory(Ok(Vec::new())));
    assert!(matches!(&p.backup_history, Some(Load::Ready(h)) if h.is_empty()));
}
