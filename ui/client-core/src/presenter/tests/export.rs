use super::*;
use application::usecases::Rerun;

/// The job of the only `StartExport` in the commands.
fn job_of(cmds: &[Command]) -> JobId {
    match cmds {
        [Command::StartExport { job, .. }] => *job,
        _ => panic!("{cmds:?}"),
    }
}

fn done(location: &str, rows: u64, truncated: bool) -> ExportOutcome {
    ExportOutcome::Done(ExportDone {
        location: location.into(),
        rows,
        bytes: rows * 10,
        truncated,
    })
}

#[test]
fn startup_asks_for_the_configured_destinations() {
    let mut p = Presenter::new(vec![], vec![]);
    assert!(
        p.take_commands()
            .iter()
            .any(|c| matches!(c, Command::LoadDestinations))
    );
}

#[test]
fn the_dialog_needs_a_result_and_picks_the_first_destination() {
    let (mut p, _) = ai_ready();
    p.open_export_dialog();
    assert!(!p.export.dialog_open, "nothing to export yet");
    let (mut p, _) = export_ready("select * from customers");
    p.open_export_dialog();
    assert!(p.export.dialog_open);
    assert_eq!(p.export.destination.as_deref(), Some("Local exports"));
    p.choose_destination("Analytics archive");
    p.choose_destination("not configured");
    assert_eq!(p.export.destination.as_deref(), Some("Analytics archive"));
}

#[test]
fn export_sends_the_statement_that_ran_to_the_chosen_destination() {
    let (mut p, tab) = export_ready("select * from customers");
    p.tab_mut(tab).expect("tab").text = "something else".into();
    p.export.format = ExportFormat::Sql;
    p.export.name = "customers".into();
    p.export.folder = "exports/today".into();
    p.open_export_dialog();
    p.choose_destination("Analytics archive");

    p.start_export();
    let cmds = p.take_commands();
    let [
        Command::StartExport {
            source,
            destination,
            folder,
            name,
            format,
            ..
        },
    ] = &cmds[..]
    else {
        panic!("{cmds:?}")
    };
    assert_eq!(
        source,
        &ExportSource::Query("select * from customers".into())
    );
    assert_eq!(destination, "Analytics archive");
    assert_eq!(
        (folder.as_str(), name.as_str()),
        ("exports/today", "customers")
    );
    assert_eq!(*format, ExportFormat::Sql);
    assert_eq!(p.export.watching.len(), 1);
    assert_eq!(p.active_jobs(), 1);
    assert_eq!(p.jobs[0].file, "exports/today/customers.sql");
}

#[test]
fn selected_rows_export_exactly_those_rows_without_running_the_query_again() {
    let (mut p, tab) = export_ready("select * from customers");
    p.open_export_dialog();
    p.tab_mut(tab).expect("tab").grid.selected.insert(1);
    assert_eq!(p.selected_row_count(), 1);
    p.export.selected_only = true;
    p.start_export();
    let cmds = p.take_commands();
    let [
        Command::StartExport {
            source: ExportSource::Rows(r),
            ..
        },
    ] = &cmds[..]
    else {
        panic!("{cmds:?}")
    };
    assert_eq!(r.rows.len(), 1);
    assert!(!r.truncated);
}

#[test]
fn asking_for_selected_rows_with_none_ticked_sends_nothing() {
    let (mut p, _) = export_ready("select 1");
    p.open_export_dialog();
    p.export.selected_only = true;
    p.start_export();
    assert!(p.take_commands().is_empty());
    assert!(matches!(&p.status, Some(Status::Error(m)) if m.contains("No rows")));
}

#[test]
fn exporting_needs_a_destination_and_ignores_double_clicks() {
    let (mut p, tab) = ai_ready();
    ran(&mut p, tab, "select 1");
    p.start_export();
    assert!(matches!(&p.status, Some(Status::Error(m)) if m.contains("Choose a destination")));
    assert!(p.take_commands().is_empty());

    let (mut p, _) = export_ready("select 1");
    p.open_export_dialog();
    p.start_export();
    p.start_export();
    assert_eq!(p.take_commands().len(), 1, "one export at a time");
}

#[test]
fn a_failed_query_cannot_be_exported() {
    let (mut p, tab) = ai_ready();
    p.handle(Event::Destinations {
        items: destinations(),
        problems: vec![],
        kinds: vec![],
    });
    p.tab_mut(tab).expect("tab").text = "bad".into();
    p.run(tab);
    p.take_commands();
    p.handle(Event::QueryFinished {
        tab,
        result: Err("syntax".into()),
    });
    p.take_commands();
    p.open_export_dialog();
    assert!(!p.export.dialog_open);
    p.start_export();
    assert!(p.take_commands().is_empty());
}

#[test]
fn export_results_are_reported_and_the_dialog_closes_only_on_success() {
    let (mut p, _) = export_ready("select 1");
    p.open_export_dialog();
    p.export.name = "x".into();
    p.start_export();
    let job = job_of(&p.take_commands());
    p.handle(Event::ExportFinished {
        job,
        outcome: ExportOutcome::Failed("`x.csv` already exists".into()),
    });
    assert!(p.export.watching.is_empty(), "a failure frees the button");
    assert!(p.export.dialog_open, "the name can be fixed and retried");
    assert_eq!(p.export.name, "x", "a failure keeps what was typed");
    assert_eq!(p.export.error.as_deref(), Some("`x.csv` already exists"));
    assert!(matches!(&p.status, Some(Status::Error(m)) if m.contains("already exists")));

    p.start_export();
    let job = job_of(&p.take_commands());
    assert_eq!(p.export.error, None);
    p.handle(Event::ExportFinished {
        job,
        outcome: done("s3://acme/exports/out.csv", 42, false),
    });
    assert!(!p.export.dialog_open && p.export.watching.is_empty());
    assert!(p.export.name.is_empty(), "the next export needs a new name");
    assert!(
        matches!(&p.status, Some(Status::Info(m)) if m.contains("42 row(s)") && m.contains("s3://acme/exports/out.csv") && !m.contains("limit"))
    );

    p.open_export_dialog();
    p.start_export();
    let job = job_of(&p.take_commands());
    p.handle(Event::ExportFinished {
        job,
        outcome: done("/tmp/big.csv", 100_000, true),
    });
    assert!(matches!(&p.status, Some(Status::Info(m)) if m.contains("more rows exist")));
}

#[test]
fn a_job_shows_its_progress_and_keeps_running_when_the_dialog_is_closed() {
    let (mut p, _) = export_ready("select 1");
    p.open_export_dialog();
    p.start_export();
    let first = job_of(&p.take_commands());
    assert_eq!(
        p.job(first).map(|j| j.state.clone()),
        Some(JobState::Queued)
    );
    p.handle(Event::ExportStarted {
        job: first,
        holds_session: false,
    });
    p.handle(Event::ExportProgress {
        job: first,
        rows: 5000,
        bytes: 64_000,
    });
    let job = p.job(first).expect("job");
    assert_eq!(
        (job.state.clone(), job.rows, job.bytes),
        (JobState::Running, 5000, 64_000)
    );

    p.close_export_dialog();
    assert!(!p.export.dialog_open);
    assert!(p.take_commands().is_empty(), "closing does not cancel");
    assert_eq!(p.active_jobs(), 1);

    // A second export may run beside it.
    p.open_export_dialog();
    assert!(p.export.watching.is_empty(), "the form, not the old job");
    p.export.name = "again".into();
    p.start_export();
    let second = job_of(&p.take_commands());
    assert_ne!(first, second);
    assert_eq!(p.active_jobs(), 2);

    // The first one ending does not close the dialog that shows the second.
    p.handle(Event::ExportFinished {
        job: first,
        outcome: done("/a.csv", 1, false),
    });
    assert!(p.export.dialog_open);
    assert_eq!(p.active_jobs(), 1);

    p.cancel_watched_jobs();
    p.cancel_job(second); // already asked
    let cmds = p.take_commands();
    assert!(
        matches!(cmds.as_slice(), [Command::CancelExport(job)] if *job == second),
        "{cmds:?}"
    );
    assert_eq!(
        p.job(second).map(|j| j.state.clone()),
        Some(JobState::Cancelling)
    );
    // Late progress does not revive it.
    p.handle(Event::ExportStarted {
        job: second,
        holds_session: false,
    });
    p.handle(Event::ExportFinished {
        job: second,
        outcome: ExportOutcome::Cancelled,
    });
    assert_eq!(
        p.job(second).map(|j| j.state.clone()),
        Some(JobState::Cancelled)
    );
    assert!(p.export.dialog_open && p.export.watching.is_empty());
    assert!(matches!(&p.status, Some(Status::Info(m)) if m.contains("cancelled")));
    p.clear_finished_jobs();
    assert!(p.jobs.is_empty());
}

#[test]
fn picked_tables_are_exported_as_one_job_and_file_each() {
    let (mut p, _) = export_ready("select 1");
    let s = SessionId(1);
    p.toggle_picked_table(s, "public", "orders");
    p.toggle_picked_table(s, "audit", "orders");
    p.toggle_picked_table(s, "public", "odd/name");
    p.toggle_picked_table(s, "public", "gone");
    p.toggle_picked_table(s, "public", "gone");
    assert_eq!(p.export_table_count(s, "public", "orders"), 3);
    assert_eq!(p.export_table_count(s, "public", "customers"), 1);

    p.export_tables(s, "public", "orders");
    assert!(p.export.dialog_open);
    p.export.folder = "dump".into();
    p.export.format = ExportFormat::Json;
    assert_eq!(
        p.export_table_files(),
        ["public.orders.json", "audit.orders.json", "odd_name.json"]
    );
    p.start_export();
    let cmds = p.take_commands();
    let sent: Vec<_> = cmds
        .iter()
        .map(|c| match c {
            Command::StartExport {
                source: ExportSource::Table { schema, table },
                name,
                folder,
                ..
            } => (
                schema.as_str(),
                table.as_str(),
                name.as_str(),
                folder.as_str(),
            ),
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(
        sent,
        [
            ("public", "orders", "public.orders.json", "dump"),
            ("audit", "orders", "audit.orders.json", "dump"),
            ("public", "odd/name", "odd_name.json", "dump"),
        ]
    );
    assert!(p.picked_tables.is_empty());
    assert_eq!(p.active_jobs(), 3);

    // One failure keeps the dialog, saying which file; the others still finish.
    let ids: Vec<JobId> = p.jobs.iter().map(|j| j.id).collect();
    p.handle(Event::ExportFinished {
        job: ids[0],
        outcome: done("/a", 1, false),
    });
    p.handle(Event::ExportFinished {
        job: ids[1],
        outcome: ExportOutcome::Failed("boom".into()),
    });
    assert!(!p.export.watching.is_empty(), "one is still running");
    p.handle(Event::ExportFinished {
        job: ids[2],
        outcome: done("/c", 1, false),
    });
    assert!(p.export.dialog_open && p.export.watching.is_empty());
    assert_eq!(
        p.export.error.as_deref(),
        Some("dump/audit.orders.json: boom")
    );
}

#[test]
fn a_table_that_was_not_picked_is_exported_alone_and_needs_no_result() {
    let (mut p, _) = ai_ready();
    p.handle(Event::Destinations {
        items: destinations(),
        problems: vec![],
        kinds: vec![],
    });
    p.toggle_picked_table(SessionId(1), "public", "orders");
    p.export_tables(SessionId(1), "public", "customers");
    p.start_export();
    let cmds = p.take_commands();
    let [Command::StartExport { source, name, .. }] = &cmds[..] else {
        panic!("{cmds:?}")
    };
    assert_eq!(
        source,
        &ExportSource::Table {
            schema: "public".into(),
            table: "customers".into()
        }
    );
    assert_eq!(name, "customers.csv");
    assert!(!p.picked_tables.is_empty(), "the picked ones were not used");

    // Disconnecting forgets the picked tables of that connection.
    p.handle(Event::Disconnected(SessionId(1)));
    assert!(p.picked_tables.is_empty());
}

#[test]
fn a_destination_that_disappears_is_dropped_from_the_choice() {
    let (mut p, _) = export_ready("select 1");
    p.open_export_dialog();
    p.choose_destination("Analytics archive");
    p.handle(Event::Destinations {
        items: destinations()[..1].to_vec(),
        problems: vec!["bad entry".into()],
        kinds: vec![],
    });
    assert_eq!(p.export.destination, None);
    assert_eq!(p.destination_problems, ["bad entry"]);
}

#[test]
fn testing_a_destination_tracks_its_state_and_ignores_repeats() {
    let (mut p, _) = export_ready("select 1");
    p.take_commands();
    p.open_storage_dialog();
    assert_eq!(p.storage_dialog, Some(Some("Local exports".into())));
    p.select_storage("Analytics archive");
    p.test_destination("Analytics archive");
    p.test_destination("Analytics archive");
    assert_eq!(p.take_commands().len(), 1);
    assert_eq!(p.destination_tests["Analytics archive"], TestState::Testing);
    p.handle(Event::DestinationTested {
        name: "Analytics archive".into(),
        result: Err("access denied".into()),
    });
    assert_eq!(
        p.destination_tests["Analytics archive"],
        TestState::Failed("access denied".into())
    );
    p.test_destination("unknown");
    assert!(p.take_commands().is_empty());
}

#[test]
fn storage_form_adds_edits_and_deletes_connections() {
    let mut p = Presenter::new(vec![], vec![]);
    p.handle(Event::Destinations {
        items: destinations(),
        problems: vec![],
        kinds: vec!["local".into()],
    });
    p.open_storage_dialog();
    p.take_commands();

    p.new_storage_form("local");
    let form = p.storage_form.as_mut().expect("form");
    form.name = "Mine".into();
    form.settings.insert("path".into(), "/data".into());
    form.secrets.insert("password".into(), "hunter2".into());
    p.test_storage_form();
    p.submit_storage_form();
    let cmds = p.take_commands();
    assert!(matches!(cmds[0], Command::TestStorageDraft(_)));
    assert!(matches!(cmds[1], Command::SaveStorage(_)));
    // A second click while saving does nothing.
    p.submit_storage_form();
    assert!(p.take_commands().is_empty());

    p.handle(Event::StorageSaved(Err("name taken".into())));
    assert_eq!(
        p.storage_form.as_ref().and_then(|f| f.error.clone()),
        Some("name taken".into())
    );
    p.handle(Event::StorageSaved(Ok(())));
    assert!(p.storage_form.is_none());
    assert_eq!(p.storage_dialog, Some(Some("Mine".into())));

    // Only app-managed connections can be edited or deleted; file ones are read-only.
    p.edit_storage_form("Local exports");
    assert!(p.storage_form.is_none());
    p.edit_storage_form("Analytics archive");
    assert!(p.storage_form.as_ref().is_some_and(|f| f.stored_secrets));
    p.request_delete_storage("Local exports");
    assert_eq!(
        p.deleting_storage, None,
        "a file's connection is not offered"
    );
    assert!(p.take_commands().is_empty());

    // Asked first: nothing is sent until the question is answered with yes.
    p.request_delete_storage("Analytics archive");
    assert!(
        p.delete_storage_question()
            .is_some_and(|q| q.contains("Analytics archive"))
    );
    assert_eq!(p.top_dialog(), Some(Dialog::DeleteStorage));
    assert!(p.take_commands().is_empty());
    p.close_dialog(Dialog::DeleteStorage);
    assert_eq!(p.deleting_storage, None);
    assert!(p.take_commands().is_empty());
    p.confirm_delete_storage();
    assert!(p.take_commands().is_empty(), "nothing was asked about");

    p.request_delete_storage("Analytics archive");
    p.confirm_delete_storage();
    assert!(matches!(
        p.take_commands().as_slice(),
        [Command::DeleteStorage(name)] if name == "Analytics archive"
    ));
    assert!(p.storage_form.is_none());
}

/// What one click of "Export" sends.
fn sent(p: &mut Presenter) -> Vec<(ExportSource, bool)> {
    p.start_export();
    p.take_commands()
        .into_iter()
        .map(|c| match c {
            Command::StartExport {
                source, confirmed, ..
            } => (source, confirmed),
            other => panic!("{other:?}"),
        })
        .collect()
}

#[test]
fn a_statement_that_writes_offers_only_the_rows_on_screen() {
    for sql in [
        "DELETE FROM t RETURNING *",
        "INSERT INTO t (a) VALUES (1) RETURNING *",
        "WITH d AS (DELETE FROM t RETURNING *) SELECT * FROM d",
    ] {
        let (mut p, _) = export_ready(sql);
        p.open_export_dialog();
        assert!(
            matches!(&p.export.rerun, Rerun::Refused(why) if why.contains("rows on screen")),
            "{sql}: {:?}",
            p.export.rerun
        );
        assert!(p.export.on_screen);
        assert!(!p.export_can_rerun());
        // Even if a view tried to ask for a rerun, the rows of the grid are sent.
        p.export.on_screen = false;
        p.export.confirm_rerun = true;
        let cmds = sent(&mut p);
        assert!(
            matches!(&cmds[..], [(ExportSource::Rows(r), false)] if r.rows.len() == 3),
            "{sql}: {cmds:?}"
        );
    }
}

#[test]
fn a_statement_that_cannot_be_understood_needs_confirmation_each_time() {
    let sql = "SELECT * FROM t SOMETHING UNHEARD OF (";
    let (mut p, _) = export_ready(sql);
    p.open_export_dialog();
    assert!(matches!(p.export.rerun, Rerun::NeedsConfirmation(_)));
    assert!(sent(&mut p).is_empty(), "nothing without confirmation");
    assert!(
        p.export
            .error
            .as_deref()
            .is_some_and(|e| e.contains("again"))
    );

    p.export.confirm_rerun = true;
    let cmds = sent(&mut p);
    assert!(
        matches!(&cmds[..], [(ExportSource::Query(q), true)] if q == sql),
        "{cmds:?}"
    );
    p.close_export_dialog();
    p.open_export_dialog();
    assert!(!p.export.confirm_rerun, "not remembered");

    // The rows on screen need none.
    p.export.on_screen = true;
    let cmds = sent(&mut p);
    assert!(matches!(&cmds[..], [(ExportSource::Rows(_), false)]));
}

#[test]
fn an_export_that_holds_the_session_says_so() {
    let (mut p, tab) = export_ready("select 1");
    p.open_export_dialog();
    p.start_export();
    let job = job_of(&p.take_commands());
    p.handle(Event::ExportStarted {
        job,
        holds_session: true,
    });
    assert!(p.job(job).is_some_and(|j| j.holds_session));
    assert!(matches!(&p.status, Some(Status::Info(m)) if m.contains("wait until it is done")));
    p.run(tab);
    assert!(matches!(&p.status, Some(Status::Info(m)) if m.contains("Waiting for the export")));
    p.take_commands();
    p.cancel(tab);
    assert!(matches!(
        p.take_commands().as_slice(),
        [Command::Cancel { tab: t, .. }] if *t == tab
    ));
}
