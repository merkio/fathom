//! Exporting a result, ticked rows and tables, and the jobs that run.
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod common;

use application::export::ExportFormat;
use client_core::presenter::Dialog;
use client_core::{Command, Event, ExportDone, ExportOutcome, ExportSource, JobId};
use common::{Harness, Server, customers, destinations};
use gpui_kit::TestAppContext;

/// A connected server showing the result of a statement, with somewhere to export to.
fn with_result(h: &mut Harness<'_>, sql: &str) -> Server {
    let server = h.connected();
    h.event(destinations());
    h.run(&server, sql, customers());
    server
}

/// The one job an export started: its number and what it exports.
fn started(h: &mut Harness<'_>) -> (JobId, ExportSource, ExportFormat, String) {
    let sent = h.asked();
    match sent.as_slice() {
        [
            Command::StartExport {
                job,
                source,
                format,
                name,
                ..
            },
        ] => (*job, source.clone(), *format, name.clone()),
        _ => panic!("{sent:?}"),
    }
}

fn done(rows: u64) -> ExportOutcome {
    ExportOutcome::Done(ExportDone {
        location: "s3://archive/customers.json".into(),
        rows,
        bytes: 2400,
        truncated: false,
    })
}

#[gpui_kit::test]
fn a_query_is_exported_with_progress_and_the_dialog_closes_when_done(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    with_result(&mut h, "select * from customers");
    h.press_on("Export...");
    assert_eq!(h.dialog(), Some(Dialog::Export));
    assert!(h.shows("Files go to s3://archive (Amazon S3)"));
    assert!(h.asked().is_empty(), "nothing is written before Export");
    h.press_on("File name");
    h.type_text("customers");
    h.press_on("JSON");
    assert!(h.shows("s3://archive/customers.json"));
    h.click("start-export");
    let (job, source, format, name) = started(&mut h);
    assert!(matches!(source, ExportSource::Query(q) if q == "select * from customers"));
    assert_eq!((format, name.as_str()), (ExportFormat::Json, "customers"));

    h.event(Event::ExportStarted {
        job,
        holds_session: false,
    });
    h.event(Event::ExportProgress {
        job,
        rows: 2,
        bytes: 1500,
    });
    assert!(h.shows("customers.json to Archive: 2 rows, 1.5 KB"));
    assert!(h.shows("1 running"));
    h.event(Event::ExportFinished {
        job,
        outcome: done(3),
    });
    assert_eq!(h.dialog(), None);
    assert!(h.shows("Exported 3 row(s) to s3://archive/customers.json"));
}

#[gpui_kit::test]
fn a_cancelled_job_says_so(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    with_result(&mut h, "select * from customers");
    h.press_on("Export...");
    h.click("start-export");
    let (job, ..) = started(&mut h);
    h.event(Event::ExportStarted {
        job,
        holds_session: true,
    });
    assert!(h.shows(client_core::presenter::HOLDS_SESSION));

    // It goes on behind the dialog, and is cancelled from the list of jobs.
    h.click("export-in-background");
    assert_eq!(h.dialog(), None);
    assert!(h.asked().is_empty());
    h.press_on("1 running");
    assert_eq!(h.dialog(), Some(Dialog::Jobs));
    // Nothing runs behind the list.
    h.key("ctrl-enter");
    assert!(h.asked().is_empty());
    h.press_on("Cancel fathom-export.csv");
    assert!(matches!(
        h.asked().as_slice(),
        [Command::CancelExport(j)] if *j == job
    ));
    assert!(h.shows("fathom-export.csv to Archive: Cancelling..."));
    h.event(Event::ExportFinished {
        job,
        outcome: ExportOutcome::Cancelled,
    });
    assert!(h.shows("fathom-export.csv to Archive: Cancelled; no file was written"));
    h.click("clear-jobs");
    assert!(h.shows("Nothing has run yet."));
    h.click("close-jobs");
    assert_eq!(h.dialog(), None);
}

#[gpui_kit::test]
fn cancel_in_the_dialog_stops_what_it_started_and_keeps_the_form(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    with_result(&mut h, "select * from customers");
    h.press_on("Export...");
    h.click("start-export");
    let (job, ..) = started(&mut h);
    h.click("cancel-export-jobs");
    assert!(matches!(
        h.asked().as_slice(),
        [Command::CancelExport(j)] if *j == job
    ));
    h.event(Event::ExportFinished {
        job,
        outcome: ExportOutcome::Cancelled,
    });
    assert_eq!(h.dialog(), Some(Dialog::Export));
    assert!(h.shows("Export of `fathom-export.csv` cancelled"));
}

#[gpui_kit::test]
fn ticked_rows_are_exported_as_they_are(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    with_result(&mut h, "select * from customers");
    h.press_on("Select row 2");
    h.press_on("Export...");
    h.press_on("Selected rows (1)");
    assert!(h.shows("Export 1 rows"));
    h.click("start-export");
    let (_, source, ..) = started(&mut h);
    let ExportSource::Rows(rows) = source else {
        panic!("{source:?}");
    };
    assert_eq!(rows.rows.len(), 1);
}

#[gpui_kit::test]
fn a_statement_that_writes_is_not_run_again_by_an_export(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    with_result(&mut h, "delete from customers returning *");
    h.press_on("Export...");
    // Running it again is not offered; the reason is said.
    assert!(!h.shows("All (3+)"));
    assert!(h.shows("On screen (3)"));
    assert!(h.shows("Exports the rows on screen; nothing is executed."));
    assert!(h.presenter(|p| matches!(p.export.rerun, application::usecases::Rerun::Refused(_))));
    h.click("start-export");
    let (_, source, ..) = started(&mut h);
    assert!(
        matches!(&source, ExportSource::Rows(r) if r.rows.len() == 3),
        "{source:?}"
    );
}

#[gpui_kit::test]
fn a_statement_fathom_cannot_read_runs_again_only_when_confirmed(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    with_result(&mut h, "frobnicate the customers");
    h.press_on("Export...");
    h.click("start-export");
    assert!(
        h.asked().is_empty(),
        "the button waits for the confirmation"
    );
    h.key("enter");
    assert!(h.asked().is_empty());
    h.press_on("Execute this statement again");
    h.click("start-export");
    let sent = h.asked();
    assert!(
        matches!(
            sent.as_slice(),
            [Command::StartExport {
                confirmed: true,
                source: ExportSource::Query(_),
                ..
            }]
        ),
        "{sent:?}"
    );
}

#[gpui_kit::test]
fn tables_picked_in_the_explorer_are_exported_one_file_each(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.connected();
    h.event(destinations());
    let text = h.text();
    h.command_click_on("customers");
    h.command_click_on("orders");
    assert_eq!(h.presenter(|p| p.picked_tables.len()), 2);
    assert!(h.shows("customers, selected for export"));
    assert_eq!(h.text(), text, "picking opens nothing");
    h.right_click_on("orders, selected for export");
    h.press_on("Export 2 tables...");
    assert_eq!(h.dialog(), Some(Dialog::Export));
    assert!(h.shows("customers.csv") && h.shows("orders.csv"));
    h.click("start-export");
    let tables: Vec<String> = h
        .sent()
        .into_iter()
        .map(|c| match c {
            Command::StartExport {
                source: ExportSource::Table { table, .. },
                ..
            } => table,
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(tables, ["customers", "orders"]);
}

#[gpui_kit::test]
fn a_table_is_exported_from_its_menu_and_picked_with_the_keyboard(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.connected();
    h.event(destinations());
    h.right_click_on("customers");
    h.press_on("Export...");
    assert_eq!(h.dialog(), Some(Dialog::Export));
    h.click("close-export");
    assert_eq!(h.dialog(), None);
    assert!(h.asked().is_empty());

    // Shift+Space picks the row the keyboard is on, from the menu too.
    h.right_click_on("orders");
    h.press_on("Select for export");
    assert_eq!(h.presenter(|p| p.picked_tables.len()), 1);
    h.command_click_on("orders, selected for export");
    assert_eq!(h.presenter(|p| p.picked_tables.len()), 0);
    h.command_click_on("orders");
    h.key("shift-space");
    assert_eq!(h.presenter(|p| p.picked_tables.len()), 0);
}
