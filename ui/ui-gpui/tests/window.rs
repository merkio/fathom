//! What belongs to the window: shortcuts, the palette, themes, layout, title and messages.
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod common;

use std::time::Duration;

use application::usecases::{ThemePreference, UiPrefs};
use client_core::presenter::Dialog;
use client_core::{Command, Event};
use common::{Harness, Start, customers};
use domain::{SavedQuery, SavedQueryId};
use gpui_kit::TestAppContext;
use gpui_kit::component::ActiveTheme as _;

fn asked(sent: Vec<Command>) -> Vec<Command> {
    sent.into_iter()
        .filter(|c| !matches!(c, Command::SaveTabs { .. } | Command::LoadHistory(_)))
        .collect()
}

#[gpui_kit::test]
fn starting_and_opening_things_runs_nothing(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    let first = h.sent();
    assert!(
        matches!(first.first(), Some(Command::LoadConnections)),
        "{first:?}"
    );
    h.connected();
    h.key("ctrl-k");
    h.type_text("cust");
    h.key("enter");
    assert!(h.text().starts_with("SELECT * FROM"));
    assert!(
        !h.sent()
            .iter()
            .any(|c| matches!(c, Command::Execute { .. })),
        "a table from the palette is not run"
    );
}

#[gpui_kit::test]
fn the_palette_searches_moves_and_runs_commands(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.connected();
    h.click("open-palette");
    assert_eq!(h.dialog(), Some(Dialog::Palette));
    assert!(h.shows("Explorer, Instances and schema tree, On"));
    // Every part of the application is offered (they were not before part 2 of N6).
    h.type_text("back up");
    assert!(h.shows("Back up databases..., Save databases of the server to a storage"));
    for _ in 0.."back up".len() {
        h.key("backspace");
    }
    h.type_text("results panel");
    h.key("enter");
    assert_eq!(h.dialog(), None);
    let sent = asked(h.sent());
    assert!(
        matches!(sent.as_slice(), [Command::SaveUiPrefs(p)] if !p.results),
        "{sent:?}"
    );
    assert!(h.try_find("results").is_none_or(|r| !r.visible()));

    h.key("ctrl-k");
    h.key("down");
    h.key("enter");
    let sent = asked(h.sent());
    assert!(
        matches!(sent.as_slice(), [Command::SaveUiPrefs(p)] if !p.explorer),
        "the second entry is the explorer: {sent:?}"
    );
    assert!(!h.shows_id("sidebar"));
    h.key("ctrl-k");
    h.key("escape");
    assert_eq!(h.dialog(), None);
}

#[gpui_kit::test]
fn shortcuts_toggle_the_panels_and_reset_them(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.connected();
    assert!(h.shows_id("sidebar") && h.shows_id("results") && !h.shows_id("history"));
    h.key("ctrl-1");
    h.key("ctrl-2");
    h.key("ctrl-h");
    assert!(!h.shows_id("sidebar") && h.shows_id("history"));
    h.key("ctrl-shift-l");
    assert!(h.shows_id("sidebar") && h.shows_id("results") && !h.shows_id("history"));
    h.key("ctrl-shift-f");
    assert!(!h.shows_id("sidebar") && h.shows_id("results"));
    let saved: Vec<UiPrefs> = h
        .sent()
        .into_iter()
        .filter_map(|c| match c {
            Command::SaveUiPrefs(p) => Some(p),
            _ => None,
        })
        .collect();
    assert_eq!(saved.len(), 5);
}

#[gpui_kit::test]
fn configured_shortcuts_replace_the_defaults_and_are_listed(cx: &mut TestAppContext) {
    let start = Start {
        keys: vec![("run_query", "F5"), ("save_query", "none")],
        ..Start::default()
    };
    let mut h = Harness::start(cx, start);
    h.connected();
    h.type_text("select 1");
    h.key("escape");
    h.key("ctrl-enter");
    assert!(asked(h.sent()).is_empty());
    h.key("f5");
    assert!(
        asked(h.sent())
            .iter()
            .any(|c| matches!(c, Command::Execute { .. }))
    );
    h.key("ctrl-k");
    h.type_text("keyboard");
    h.key("enter");
    assert_eq!(h.dialog(), Some(Dialog::Shortcuts));
    assert!(h.shows("F5") && h.shows("not assigned"));
    assert!(h.presenter(|p| p.actions().any(|a| a == client_core::Action::AskAi)));
    h.click("close-shortcuts");
    assert_eq!(h.dialog(), None);
}

#[gpui_kit::test]
fn the_run_shortcut_does_nothing_behind_a_dialog(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.connected();
    h.type_text("select 1");
    h.click("manage-instances");
    h.sent();
    h.key("ctrl-enter");
    assert!(asked(h.sent()).is_empty());
}

#[gpui_kit::test]
fn saving_a_query_asks_for_a_name_and_the_list_opens_and_deletes(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    let server = h.connected();
    h.type_text("select 1");
    h.key("escape");
    h.key("ctrl-s");
    assert_eq!(h.dialog(), Some(Dialog::SaveQuery));
    h.type_text("one");
    h.key("enter");
    let sent = asked(h.sent());
    let [Command::SaveQuery { tab, draft }] = sent.as_slice() else {
        panic!("{sent:?}");
    };
    assert_eq!(
        (*tab, draft.name.as_str(), draft.text.as_str()),
        (server.tab, "one", "select 1")
    );
    let query = SavedQuery {
        id: SavedQueryId::new(),
        name: "one".into(),
        text: "select 1".into(),
        connection: None,
        updated_at: std::time::UNIX_EPOCH,
    };
    h.event(Event::QuerySaved {
        tab: server.tab,
        result: Ok(query.clone()),
    });
    assert_eq!(h.dialog(), None);
    assert!(h.shows("Saved `one`"));
    // The tab now carries the name, and says when it differs.
    h.press_on("SQL editor");
    h.key("end");
    h.type_text("1");
    assert!(h.shows("one, unsaved changes"), "{:#?}", h.labels());

    h.press_on("Close one");
    h.sent();
    h.press_on("one");
    assert_eq!(h.text(), "select 1");
    h.press_on("Delete saved query one");
    assert!(asked(h.sent()).is_empty(), "asked first");
    h.press_on("Keep");
    h.press_on("Delete saved query one");
    h.press_on("Delete");
    let sent = asked(h.sent());
    assert!(
        matches!(sent.as_slice(), [Command::DeleteSavedQuery(id)] if *id == query.id),
        "{sent:?}"
    );
}

#[gpui_kit::test]
fn the_theme_follows_the_preference_and_the_system(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.loaded(Vec::new());
    let dark = |h: &mut Harness<'_>| h.window_update(|_, cx| cx.theme().mode.is_dark());
    assert!(!dark(&mut h), "the test platform is light");
    h.click("theme");
    let sent = h.sent();
    assert!(
        matches!(sent.as_slice(), [Command::SaveUiPrefs(p)] if p.theme == ThemePreference::Light),
        "{sent:?}"
    );
    h.click("theme");
    assert!(dark(&mut h));
    h.event(Event::UiPrefs(Ok(UiPrefs {
        theme: ThemePreference::Light,
        ..UiPrefs::default()
    })));
    assert!(!dark(&mut h));
}

#[gpui_kit::test]
fn the_title_names_the_place_and_errors_are_announced(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.connected();
    let title = {
        let window = h.window;
        gpui_kit::VisualTestContext::from_window(window, h.cx).window_title()
    };
    assert_eq!(
        title.as_deref(),
        Some("Fathom \u{2014} Warehouse / shop / Warehouse #1")
    );
    h.event(Event::Notice(Err("disk full".into())));
    assert!(h.shows("disk full"));
}

#[gpui_kit::test]
fn the_window_and_panel_sizes_are_remembered(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.connected();
    h.advance(Duration::from_secs(1));
    h.layouts.borrow_mut().clear();
    let window = h.window;
    h.cx.simulate_window_resize(
        window,
        gpui_kit::size(gpui_kit::px(1000.), gpui_kit::px(700.)),
    );
    h.draw();
    h.advance(Duration::from_secs(1));
    let saved = h.layouts.borrow().last().copied().expect("saved");
    assert_eq!((saved.width, saved.height), (Some(1000.), Some(700.)));
    assert!(!saved.maximized);
}

#[gpui_kit::test]
fn a_result_stays_with_its_tab_and_keys_reach_the_menu(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    let server = h.connected();
    h.run(&server, "select * from customers", customers());
    h.window_update(|window, cx| {
        window.dispatch_action(Box::new(ui_gpui::actions::NewQuery), cx);
    });
    h.draw();
    assert!(h.shows("Run a query to see results"));
    h.press_on("Warehouse #1");
    assert!(h.shows("Olivia"));
}

#[gpui_kit::test]
fn the_menu_bar_drawn_in_the_window_runs_commands(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.connected();
    h.press_on("View");
    h.press_on("Command palette");
    assert_eq!(h.dialog(), Some(Dialog::Palette));
}

#[gpui_kit::test]
fn f6_takes_the_keyboard_round_the_panes(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    let server = h.connected();
    h.run(&server, "select * from customers", customers());
    // From the editor to the results: the first cell.
    h.key("f6");
    h.key("ctrl-c");
    assert_eq!(h.clipboard(), "1");
    // On to the explorer, and down to a row of it.
    h.key("f6");
    h.key("down");
    // And round to the editor again.
    h.key("f6");
    h.type_text("x");
    assert_eq!(h.text(), "select * from customersx");
    h.key("shift-f6");
    h.key("shift-f6");
    h.key("ctrl-c");
    assert_eq!(h.clipboard(), "1");
}

#[gpui_kit::test]
fn tab_moves_between_the_fields_of_a_form(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.loaded(Vec::new());
    h.click("add-instance");
    h.type_text("Shop");
    h.key("tab");
    h.key("ctrl-a");
    h.type_text("db.internal");
    let form = h.presenter(|p| p.form.clone()).expect("form");
    assert_eq!(
        (form.name.as_str(), form.host.as_str()),
        ("Shop", "db.internal")
    );
}

/// Every control assistive technology can reach says what it is.
#[gpui_kit::test]
fn every_control_has_a_name(cx: &mut TestAppContext) {
    use gpui_kit::Role;
    use gpui_kit::test::TestQueryExt as _;

    let mut h = Harness::new(cx);
    let server = h.connected();
    h.run(&server, "select * from customers", customers());
    let unnamed = |h: &mut Harness<'_>| -> Vec<String> {
        h.window_update(|window, _| {
            [
                Role::Button,
                Role::CheckBox,
                Role::TextInput,
                Role::MultilineTextInput,
                Role::Tab,
                Role::TreeItem,
                Role::ListBoxOption,
                Role::MenuItem,
            ]
            .into_iter()
            .flat_map(|role| window.find_all_by_role(role))
            .filter(|e| e.visible() && e.label().is_none_or(str::is_empty))
            .map(|e| format!("{e:?}"))
            .collect()
        })
    };
    let mut found = unnamed(&mut h);
    h.press_on("Select row 1");
    h.click("delete-rows");
    for open in ["review-changes", "open-palette", "manage-instances"] {
        h.click(open);
        found.extend(unnamed(&mut h));
        h.key("escape");
    }
    h.click("add-instance");
    found.extend(unnamed(&mut h));
    assert!(found.is_empty(), "{found:#?}");
}

#[gpui_kit::test]
fn with_nothing_open_a_start_screen_offers_the_connections(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    let profile = common::postgres("Warehouse");
    let id = profile.id;
    h.loaded(vec![profile]);
    assert!(h.shows_id("start-screen"));
    assert!(!h.shows_id("results"), "no empty results area");
    h.press_on("Connect to Warehouse");
    assert!(matches!(
        h.asked().as_slice(),
        [Command::Connect(c)] if *c == id
    ));
    h.click("start-add");
    assert_eq!(h.dialog(), Some(Dialog::ConnectionForm));
    h.key("escape");
    h.click("start-settings");
    assert_eq!(h.dialog(), Some(Dialog::Settings));
}
