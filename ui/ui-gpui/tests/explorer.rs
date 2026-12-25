//! The explorer: databases, visibility, the search box, opening tables and the keyboard.
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod common;

use client_core::presenter::Dialog;
use client_core::{Command, Event, SessionId};
use common::{Harness, databases, shop};
use gpui_kit::TestAppContext;

#[gpui_kit::test]
fn lists_the_databases_and_hides_system_ones_until_asked(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.connected();
    for shown in [
        "shop",
        "archive",
        "public",
        "Tables, 2",
        "customers",
        "orders",
        "Views, 1",
    ] {
        assert!(h.shows(shown), "{shown}: {:#?}", h.labels());
    }
    assert!(!h.shows("locked, no access") && !h.shows("template1, system"));
    assert!(!h.shows("recent_orders"), "views start folded");
    h.press_on("Views, 1");
    assert!(h.shows("recent_orders"));

    h.click("all-databases");
    let sent = h.sent();
    assert!(
        matches!(sent.as_slice(), [Command::SaveUiPrefs(p)] if p.all_databases),
        "{sent:?}"
    );
    assert!(h.shows("locked, no access") && h.shows("template1, system"));
}

#[gpui_kit::test]
fn unfolding_a_closed_database_opens_it(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    let server = h.connected();
    assert!(!h.shows("Open"));
    h.press_on("archive");
    let sent = h.sent();
    assert!(
        matches!(sent.as_slice(), [Command::OpenDatabase { connection, database }]
            if *connection == server.id && database == "archive"),
        "{sent:?}"
    );
    assert!(h.shows("Opening..."));
    h.event(Event::DatabaseOpened {
        connection: server.id,
        database: "archive".into(),
        result: Err("permission denied".into()),
    });
    assert!(h.shows("permission denied") && h.shows("Retry"));
    h.sent();
    h.press_on("Retry");
    let sent = h.sent();
    assert!(
        matches!(sent.as_slice(), [Command::OpenDatabase { .. }]),
        "{sent:?}"
    );
    h.event(Event::DatabaseOpened {
        connection: server.id,
        database: "archive".into(),
        result: Ok(SessionId(2)),
    });
    let sent = h.sent();
    assert!(
        sent.iter()
            .any(|c| matches!(c, Command::LoadSchema(SessionId(2)))),
        "{sent:?}"
    );
}

#[gpui_kit::test]
fn a_table_opens_as_a_select_that_is_not_run(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.connected();
    h.press_on("customers");
    assert_eq!(
        h.text(),
        "SELECT * FROM \"public\".\"customers\" LIMIT 100;"
    );
    assert!(
        !h.sent()
            .iter()
            .any(|c| matches!(c, Command::Execute { .. })),
        "nothing runs by opening"
    );
}

#[gpui_kit::test]
fn the_keyboard_moves_through_the_tree_and_opens_a_table(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.connected();
    // Puts the keyboard in the tree without unfolding anything.
    h.press_on("Tables, 2");
    h.press_on("Tables, 2");
    h.key("down");
    h.key("enter");
    assert_eq!(
        h.text(),
        "SELECT * FROM \"public\".\"customers\" LIMIT 100;"
    );
    assert!(
        !h.sent()
            .iter()
            .any(|c| matches!(c, Command::Execute { .. }))
    );
}

#[gpui_kit::test]
fn the_search_box_filters_the_tree(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.connected();
    h.press_on("Find an object");
    h.type_text("cust");
    assert!(h.shows("customers"));
    assert!(!h.shows("orders"));
}

#[gpui_kit::test]
fn the_instances_dialog_saves_what_the_explorer_shows(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    let server = h.connected();
    h.click("manage-instances");
    assert_eq!(h.dialog(), Some(Dialog::Instances));
    assert!(h.shows("2 of 2 databases selected \u{00B7} Hiding does not disconnect a database."));
    h.press_on("archive");
    let sent = h.sent();
    assert!(sent.is_empty(), "nothing is saved before Save: {sent:?}");
    h.click("save-visibility");
    let sent = h.sent();
    assert!(
        matches!(sent.as_slice(), [Command::SaveVisibility { connection, visible }]
            if *connection == server.id && visible == &["shop"]),
        "{sent:?}"
    );
    assert_eq!(h.dialog(), None);
    assert!(!h.shows("archive"));
}

#[gpui_kit::test]
fn an_instance_is_refreshed_and_disconnected_from_its_menu(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.connected();
    h.press_on("Actions for Warehouse");
    h.press_on("Refresh schema");
    let sent = h.sent();
    assert!(
        sent.iter().any(|c| matches!(c, Command::LoadSchema(_)))
            && sent.iter().any(|c| matches!(c, Command::LoadDatabases(_))),
        "{sent:?}"
    );
    h.event(Event::Databases {
        session: SessionId(1),
        result: Ok(databases()),
    });
    h.event(Event::Schema {
        session: SessionId(1),
        result: Ok(shop()),
    });
    h.sent();
    h.right_click_on("Warehouse, db.local:5432");
    h.press_on("Disconnect");
    let sent = h.sent();
    assert!(
        sent.iter()
            .any(|c| matches!(c, Command::Disconnect(SessionId(1)))),
        "{sent:?}"
    );
    h.event(Event::Disconnected(SessionId(1)));
    assert!(h.shows("Warehouse, postgres \u{00B7} Disconnected"));
    assert!(h.shows("Not connected"));
}

#[gpui_kit::test]
fn a_database_is_closed_and_queried_from_its_menu(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    let server = h.connected();
    h.press_on("Actions for archive");
    h.press_on("New query here");
    let sent = h.sent();
    assert!(
        sent.iter()
            .any(|c| matches!(c, Command::OpenDatabase { database, .. } if database == "archive")),
        "{sent:?}"
    );
    h.event(Event::DatabaseOpened {
        connection: server.id,
        database: "archive".into(),
        result: Ok(SessionId(2)),
    });
    h.sent();
    h.press_on("Actions for archive");
    h.press_on("Close");
    let sent = h.sent();
    assert!(
        matches!(sent.as_slice(), [Command::Disconnect(SessionId(2))]),
        "{sent:?}"
    );
}
