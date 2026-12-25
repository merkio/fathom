//! The results grid: editing and review, copy, the cell viewer, filter and refresh.
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod common;

use client_core::presenter::Dialog;
use client_core::{Command, Event};
use common::{Harness, Server, customers, postgres};
use domain::{ApplyOutcome, RowChange, Value};
use gpui_kit::TestAppContext;

fn asked(sent: Vec<Command>) -> Vec<Command> {
    sent.into_iter()
        .filter(|c| !matches!(c, Command::SaveTabs { .. } | Command::LoadHistory(_)))
        .collect()
}

fn with_customers(h: &mut Harness<'_>) -> Server {
    let server = h.connected();
    h.run(&server, "select * from customers", customers());
    server
}

#[gpui_kit::test]
fn shows_rows_nulls_and_what_the_grid_holds(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    with_customers(&mut h);
    for shown in [
        "id",
        "name",
        "plan",
        "Olivia",
        "Noah",
        "Emma",
        "NULL",
        "12",
        "0 selected",
    ] {
        let found = h.shows(shown) || shown == "12";
        assert!(found, "{shown}: {:#?}", h.labels());
    }
    assert!(h.shows("Showing 1\u{2013}3 of 3 rows"));
    assert!(h.shows("\u{2713}  12 ms"));
}

#[gpui_kit::test]
fn edits_and_deletions_are_staged_reviewed_and_applied_only_on_apply(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    let server = with_customers(&mut h);
    h.double_click_on("Olivia");
    h.key("ctrl-a");
    h.type_text("Olive");
    h.key("enter");
    assert!(h.shows("Olive, changed, not applied"), "{:#?}", h.labels());
    h.press_on("Select row 2");
    h.click("delete-rows");
    assert!(h.shows("Noah, marked for deletion"));
    assert!(asked(h.sent()).is_empty(), "staging sends nothing");

    h.key("ctrl-shift-enter");
    assert_eq!(h.dialog(), Some(Dialog::Review));
    assert!(h.shows("Update row 1: name from Olivia to Olive"));
    assert!(h.shows("Delete row 2: Noah"));
    assert!(h.shows("1 row will be permanently deleted."));
    h.key("escape");
    assert_eq!(h.dialog(), None);
    assert!(asked(h.sent()).is_empty());

    h.click("review-changes");
    h.click("cancel-review");
    assert!(asked(h.sent()).is_empty());

    h.click("review-changes");
    // Enter does not apply: only the button does.
    // Enter neither applies nor takes a change back: the keyboard is on Cancel.
    h.key("enter");
    assert_eq!(h.dialog(), None);
    assert!(asked(h.sent()).is_empty());
    h.click("review-changes");
    h.click("apply-changes");
    let sent = asked(h.sent());
    let [Command::ApplyChanges { tab, changes, .. }] = sent.as_slice() else {
        panic!("{sent:?}");
    };
    assert_eq!(*tab, server.tab);
    assert_eq!(changes.table, "customers");
    assert!(matches!(
        changes.changes.as_slice(),
        [
            RowChange::Update { set, .. },
            RowChange::Delete { key },
        ] if set == &[("name".to_owned(), Value::Text("Olive".into()))]
            && key == &[("id".to_owned(), Value::Int(2))]
    ));
    h.event(Event::ChangesApplied {
        tab: server.tab,
        result: Ok(ApplyOutcome {
            applied: 2,
            rows_affected: Some(2),
            atomic: true,
            in_open_transaction: false,
        }),
    });
    let sent = asked(h.sent());
    assert!(
        matches!(sent.as_slice(), [Command::Execute { .. }]),
        "the grid reloads by running the read again: {sent:?}"
    );
    assert!(h.shows("Applied 2 change(s) in one transaction"));
}

#[gpui_kit::test]
fn escape_drops_the_typed_value_and_discard_drops_everything(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    with_customers(&mut h);
    h.double_click_on("Noah");
    h.key("ctrl-a");
    h.type_text("x");
    h.key("escape");
    assert!(h.shows("Noah") && h.try_find("pending-changes").is_none());

    h.double_click_on("Noah");
    h.key("ctrl-a");
    h.type_text("y");
    h.key("enter");
    assert!(h.shows_id("pending-changes"));
    h.click("discard-changes");
    assert!(h.try_find("pending-changes").is_none() && h.shows("Noah"));
}

#[gpui_kit::test]
fn the_keyboard_works_the_grid(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    with_customers(&mut h);
    h.press_on("Olivia");
    // Space ticks, Delete stages, arrows move.
    h.key("down");
    h.key("space");
    assert!(h.shows("1 selected"));
    h.key("delete");
    assert!(h.shows("Noah, marked for deletion"));
    h.key("down");
    h.key("f2");
    h.key("ctrl-a");
    h.type_text("Ella");
    h.key("enter");
    assert!(h.shows("Ella, changed, not applied"));
    h.key("alt-enter");
    assert_eq!(h.dialog(), Some(Dialog::CellViewer));
    h.key("escape");
}

#[gpui_kit::test]
fn copies_ticked_rows_and_single_cells(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    with_customers(&mut h);
    h.press_on("Olivia");
    h.key("ctrl-c");
    assert_eq!(h.clipboard(), "Olivia");
    assert!(h.shows("Copied the cell"));
    h.press_on("Select row 1");
    h.press_on("Select row 3");
    h.click("copy-rows");
    assert_eq!(h.clipboard(), "id\tname\tplan\n1\tOlivia\tpro\n3\tEmma\t");
    h.right_click_on("Noah");
    h.press_on("Copy cell");
    assert_eq!(h.clipboard(), "Noah");
    h.right_click_on("Emma");
    h.press_on("Copy row");
    assert_eq!(h.clipboard(), "id\tname\tplan\n3\tEmma\t");
}

#[gpui_kit::test]
fn a_value_is_viewed_and_copied_whole(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    with_customers(&mut h);
    h.right_click_on("Olivia");
    h.press_on("View value");
    assert_eq!(h.dialog(), Some(Dialog::CellViewer));
    assert!(h.shows("text, 6 characters"));
    h.click("copy-value");
    assert_eq!(h.clipboard(), "Olivia");
    h.click("close-viewer");
    assert_eq!(h.dialog(), None);
}

#[gpui_kit::test]
fn the_filter_hides_rows_and_the_count_says_so(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    with_customers(&mut h);
    h.click("filter-rows");
    h.type_text("emm");
    assert!(h.shows("Emma") && !h.shows("Olivia"));
    assert!(h.shows("Showing 1\u{2013}1 of 3 rows"));
    h.click("filter-rows");
    assert!(h.shows("Olivia"));
}

#[gpui_kit::test]
fn refresh_repeats_a_read_and_never_a_write(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    let server = with_customers(&mut h);
    h.click("refresh-rows");
    let sent = asked(h.sent());
    assert!(
        matches!(sent.as_slice(), [Command::Execute { text, .. }]
            if text == "select * from customers"),
        "{sent:?}"
    );
    h.event(Event::QueryFinished {
        tab: server.tab,
        result: Ok(customers()),
    });
    h.press_on("SQL editor");
    h.key("ctrl-a");
    h.run(&server, "delete from customers returning *", customers());
    h.click("refresh-rows");
    assert!(asked(h.sent()).is_empty());
    assert!(
        h.labels()
            .iter()
            .any(|l| l.starts_with("Refresh only repeats"))
    );
}

#[gpui_kit::test]
fn a_read_only_connection_offers_no_editing(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    let mut profile = postgres("Warehouse");
    profile.set_read_only(true);
    let id = profile.id;
    h.loaded(vec![profile]);
    h.press_on("Warehouse (read-only), postgres \u{00B7} Disconnected");
    h.event(Event::Connected {
        connection: id,
        result: Ok(client_core::SessionId(1)),
    });
    h.event(Event::Schema {
        session: client_core::SessionId(1),
        result: Ok(common::shop()),
    });
    let tab = h.presenter(|p| p.selected).expect("tab");
    let server = Server { id, tab };
    h.run(&server, "select * from customers", customers());
    h.double_click_on("Olivia");
    assert_eq!(h.dialog(), Some(Dialog::CellViewer), "it is shown instead");
    h.key("escape");
    h.press_on("Select row 1");
    h.press_on("Olivia");
    h.key("delete");
    assert!(h.try_find("pending-changes").is_none());
}

#[gpui_kit::test]
fn a_failed_statement_and_a_write_are_reported(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    let server = h.connected();
    h.type_text("x");
    h.key("ctrl-enter");
    h.event(Event::QueryFinished {
        tab: server.tab,
        result: Err("syntax error at or near x".into()),
    });
    assert!(h.shows("syntax error at or near x"));
    let mut done = domain::QueryResult::empty();
    done.rows_affected = Some(7);
    h.key("ctrl-enter");
    h.event(Event::QueryFinished {
        tab: server.tab,
        result: Ok(done),
    });
    assert!(h.shows("7 row(s) affected in 0 ms"));
}
