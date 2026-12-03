use super::*;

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
        Command::Export {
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
    assert!(p.export.running);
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
        Command::Export {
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
    let (mut p, tab) = export_ready("select 1");
    p.open_export_dialog();
    p.export.name = "x".into();
    p.start_export();
    p.take_commands();
    p.handle(Event::Exported {
        tab,
        result: Err("`x.csv` already exists".into()),
    });
    assert!(!p.export.running, "a failure frees the button");
    assert!(p.export.dialog_open, "the name can be fixed and retried");
    assert_eq!(p.export.name, "x", "a failure keeps what was typed");
    assert!(matches!(&p.status, Some(Status::Error(m)) if m.contains("already exists")));

    p.start_export();
    p.take_commands();
    p.handle(Event::Exported {
        tab,
        result: Ok(ExportDone {
            location: "s3://acme/exports/out.csv".into(),
            rows: 42,
            truncated: false,
        }),
    });
    assert!(!p.export.dialog_open && !p.export.running);
    assert!(p.export.name.is_empty(), "the next export needs a new name");
    assert!(
        matches!(&p.status, Some(Status::Info(m)) if m.contains("42 row(s)") && m.contains("s3://acme/exports/out.csv") && !m.contains("limit"))
    );

    p.handle(Event::Exported {
        tab,
        result: Ok(ExportDone {
            location: "/tmp/big.csv".into(),
            rows: 100_000,
            truncated: true,
        }),
    });
    assert!(matches!(&p.status, Some(Status::Info(m)) if m.contains("more rows exist")));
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
    p.delete_storage("Local exports");
    assert!(p.take_commands().is_empty());
    p.delete_storage("Analytics archive");
    assert!(matches!(p.take_commands()[0], Command::DeleteStorage(_)));
    assert!(p.storage_form.is_none());
}
