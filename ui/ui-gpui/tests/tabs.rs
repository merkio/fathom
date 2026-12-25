//! Tabs, their databases, and what comes back when a connection is opened again.
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod common;

use std::time::Duration;

use application::usecases::SavedTab;
use client_core::presenter::Dialog;
use client_core::{Command, Event, SessionId};
use common::{Harness, customers, postgres};
use gpui_kit::TestAppContext;

/// What was sent apart from saving the tabs, which happens on its own.
fn asked(sent: Vec<Command>) -> Vec<Command> {
    sent.into_iter()
        .filter(|c| !matches!(c, Command::SaveTabs { .. }))
        .collect()
}

fn executes(sent: &[Command]) -> bool {
    sent.iter().any(|c| matches!(c, Command::Execute { .. }))
}

#[gpui_kit::test]
fn tabs_are_added_selected_and_closed_each_with_its_own_text(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.connected();
    h.type_text("select 1");
    h.click("new-tab");
    assert_eq!(h.text(), "");
    h.type_text("select 2");
    h.press_on("Warehouse #1");
    assert_eq!(h.text(), "select 1");
    // The editor shows the tab's own text again, and typing goes on in it.
    h.key("end");
    h.type_text("1");
    assert_eq!(h.text(), "select 11");
    h.press_on("Close Warehouse #1");
    assert!(!h.shows("Warehouse #1"));
    assert_eq!(h.text(), "select 2");
    assert!(!executes(&h.sent()));
}

#[gpui_kit::test]
fn a_tab_switches_its_database_and_saves_it_as_the_default(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    let server = h.connected();
    assert!(!h.shows("Set as default"), "shop is the default already");
    h.click("database");
    assert!(h.shows("archive") && !h.shows("template1  (system)"));
    h.press_on("archive");
    let sent = h.sent();
    assert!(
        sent.iter()
            .any(|c| matches!(c, Command::OpenDatabase { database, .. } if database == "archive")),
        "{sent:?}"
    );
    assert!(h.shows("Opening..."));
    // Nothing runs while the database is on its way.
    h.type_text("select 1");
    h.key("ctrl-enter");
    assert!(!executes(&h.sent()));
    h.event(Event::DatabaseOpened {
        connection: server.id,
        database: "archive".into(),
        result: Ok(SessionId(2)),
    });
    h.sent();
    h.key("ctrl-enter");
    let sent = h.sent();
    assert!(
        sent.iter().any(|c| matches!(
            c,
            Command::Execute {
                session: SessionId(2),
                ..
            }
        )),
        "{sent:?}"
    );
    h.event(Event::QueryFinished {
        tab: server.tab,
        result: Ok(customers()),
    });
    h.click("set-default");
    let sent = h.sent();
    assert!(
        sent.iter()
            .any(|c| matches!(c, Command::SetDefaultDatabase { database, .. }
            if database == "archive")),
        "{sent:?}"
    );
}

#[gpui_kit::test]
fn switching_databases_asks_before_dropping_staged_edits(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    let server = h.connected();
    h.run(&server, "select * from customers", customers());
    h.press_on("Select row 1");
    h.click("delete-rows");
    h.sent();

    h.click("database");
    h.press_on("archive");
    assert_eq!(h.dialog(), Some(Dialog::SwitchDatabase));
    assert!(asked(h.sent()).is_empty());
    h.click("cancel-switch");
    assert_eq!(h.dialog(), None);
    assert!(
        h.shows("1 pending change: 0 edits \u{00B7} 1 deletion \u{00B7} not applied to database")
    );

    h.click("database");
    h.press_on("archive");
    h.key("escape");
    assert_eq!(h.dialog(), None);
    assert!(asked(h.sent()).is_empty());

    h.click("database");
    h.press_on("archive");
    h.click("confirm-switch");
    let sent = asked(h.sent());
    assert!(
        matches!(sent.as_slice(), [Command::OpenDatabase { .. }]),
        "{sent:?}"
    );
}

#[gpui_kit::test]
fn tabs_come_back_on_reconnect_and_nothing_runs(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    let profile = postgres("Warehouse");
    let id = profile.id;
    h.loaded(vec![profile]);
    h.press_on("Warehouse, postgres \u{00B7} Disconnected");
    h.event(Event::Connected {
        connection: id,
        result: Ok(SessionId(1)),
    });
    h.sent();
    h.event(Event::Tabs {
        connection: id,
        result: Ok(vec![
            SavedTab {
                title: "cleanup".into(),
                text: "delete from orders".into(),
                database: Some("shop".into()),
                saved: None,
            },
            SavedTab {
                title: "report".into(),
                text: "select 1".into(),
                database: Some("archive".into()),
                saved: None,
            },
        ]),
    });
    assert!(h.shows("cleanup") && h.shows("report"));
    assert_eq!(h.text(), "delete from orders");
    let sent = h.sent();
    assert!(!executes(&sent), "nothing runs by opening: {sent:?}");
    // The other tab's database is opened when the tab is looked at.
    h.press_on("report");
    let sent = h.sent();
    assert!(
        sent.iter()
            .any(|c| matches!(c, Command::OpenDatabase { database, .. } if database == "archive")),
        "{sent:?}"
    );
    assert!(!executes(&sent));
}

#[gpui_kit::test]
fn typed_text_is_saved_after_a_moment_and_on_quit(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.connected();
    h.type_text("s");
    let sent = h.sent();
    assert!(
        matches!(sent.as_slice(), [.., Command::SaveTabs { .. }] | []),
        "{sent:?}"
    );
    h.type_text("elect 1");
    // The presenter paces the saving by the machine's clock, the window wakes by the test's.
    std::thread::sleep(Duration::from_millis(2100));
    h.advance(Duration::from_secs(3));
    let saved = h.sent().into_iter().rev().find_map(|c| match c {
        Command::SaveTabs { tabs, .. } => Some(tabs),
        _ => None,
    });
    assert_eq!(saved.expect("saved by the timer")[0].text, "select 1");

    h.type_text("2");
    h.sent();
    let workbench = h.workbench.clone();
    h.cx.update(|cx| {
        let model = workbench.read(cx).model().clone();
        model.update(cx, |m, _| m.close());
    });
    let sent = h.sent();
    assert!(
        matches!(sent.as_slice(), [Command::SaveTabs { tabs, .. }] if tabs[0].text == "select 12"),
        "{sent:?}"
    );
    assert!(*h.backend.closed.borrow());
}
