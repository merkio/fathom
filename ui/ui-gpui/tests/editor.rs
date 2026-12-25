//! The editor: completion, signature help, snippets, `*` expansion, underlines, and what the
//! keys do while each of them is showing.
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod common;

use std::time::Duration;

use client_core::{Command, Event};
use common::{Harness, customers};
use gpui_kit::TestAppContext;
use gpui_kit::test::{TestInput, TestQueryExt as _};

fn rows(h: &mut Harness<'_>) -> Vec<String> {
    h.labels()
        .into_iter()
        .filter(|l| l.starts_with("tbl ") || l.starts_with("col ") || l.starts_with("kw "))
        .collect()
}

#[gpui_kit::test]
fn completion_shows_while_typing_and_tab_accepts(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.connected();
    h.type_text("select * from cus");
    assert!(h.shows_id("completion"), "{:#?}", h.labels());
    assert!(h.shows("tbl customers c, public"), "{:#?}", rows(&mut h));
    h.key("tab");
    assert_eq!(h.text(), "select * from customers c");
    assert!(!h.shows_id("completion"));
    assert!(
        h.sent()
            .iter()
            .all(|c| !matches!(c, Command::Execute { .. }))
    );
}

#[gpui_kit::test]
fn enter_is_a_new_line_until_a_row_is_chosen(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.connected();
    h.type_text("select * from cus");
    h.key("enter");
    assert_eq!(h.text(), "select * from cus\n");

    h.key("ctrl-a");
    h.type_text("select * from cus");
    h.key("down");
    h.key("enter");
    assert_eq!(h.text(), "select * from customers c");
}

#[gpui_kit::test]
fn escape_closes_the_popup_and_the_editor_keeps_the_keyboard(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.connected();
    h.type_text("select * from cus");
    h.key("escape");
    assert!(!h.shows_id("completion"));
    h.type_text("t");
    assert_eq!(h.text(), "select * from cust");
    assert!(h.shows_id("completion"), "a new edit shows it again");
}

#[gpui_kit::test]
fn the_shortcut_asks_for_completions_where_none_show(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.connected();
    h.type_text("select * from ");
    assert!(!h.shows_id("completion"));
    h.key("ctrl-space");
    assert!(h.shows_id("completion"));
    assert!(h.shows("tbl orders o, public"), "{:#?}", rows(&mut h));
    // Asked for: Enter accepts.
    h.key("enter");
    assert!(
        h.text().starts_with("select * from customers"),
        "{}",
        h.text()
    );
}

#[gpui_kit::test]
fn a_snippet_is_filled_in_stop_by_stop(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.connected();
    h.type_text("insert into cus");
    h.key("tab");
    h.type_text(" ");
    let after_table = h.text();
    h.key("ctrl-space");
    h.key("tab");
    let text = h.text();
    assert!(text.len() > after_table.len(), "{text}: {:#?}", h.labels());
    assert!(text.contains("values") || text.contains("VALUES"), "{text}");
    // The first placeholder is selected: typing replaces it, Tab goes to the next.
    h.type_text("7");
    h.key("tab");
    h.type_text("'x'");
    let filled = h.text();
    assert!(filled.contains('7') && filled.contains("'x'"), "{filled}");
}

#[gpui_kit::test]
fn a_star_is_expanded_only_on_request(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.connected();
    h.type_text("select * from customers");
    // Back behind the star.
    h.key("home");
    for _ in 0..8 {
        h.key("right");
    }
    assert!(!h.shows_id("completion"));
    h.key("ctrl-space");
    h.key("enter");
    let text = h.text();
    assert!(
        text.contains("id") && text.contains("plan") && !text.contains('*'),
        "{text}"
    );
}

#[gpui_kit::test]
fn the_signature_of_the_call_shows_until_dismissed(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.connected();
    h.type_text("select count(");
    assert_eq!(h.label("signature-help"), "COUNT(expression) -> integer");
    h.key("escape");
    assert!(!h.shows_id("signature-help"));
}

#[gpui_kit::test]
fn unknown_names_are_underlined_and_explained(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.connected();
    h.type_text("select nme from customers");
    assert!(
        h.label("problems").contains("Unknown column `nme`"),
        "{}",
        h.label("problems")
    );
    assert!(!h.shows_id("diagnostic"));
    // Over the word after `select `.
    h.hover_on_editor(92.0, 14.0);
    assert!(h.label("diagnostic").contains("Did you mean: name?"));

    h.click("layout-menu");
    h.press_on("Underline unknown names");
    let sent = h.sent();
    assert!(
        sent.iter()
            .any(|c| matches!(c, Command::SaveUiPrefs(p) if !p.diagnostics)),
        "{sent:?}"
    );
    assert!(h.try_find("problems").is_none());
}

#[gpui_kit::test]
fn aliases_are_left_out_when_switched_off(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.connected();
    h.click("layout-menu");
    h.press_on("Table aliases in completion");
    assert!(
        h.sent()
            .iter()
            .any(|c| matches!(c, Command::SaveUiPrefs(p) if !p.table_aliases))
    );
    h.press_on("SQL editor");
    h.type_text("select * from cus");
    h.key("tab");
    assert_eq!(h.text(), "select * from customers");
}

#[gpui_kit::test]
fn history_puts_its_text_in_the_editor_without_running_it(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    let server = h.connected();
    h.key("ctrl-h");
    h.event(Event::History {
        connection: server.id,
        result: Ok(vec![application::ports::HistoryEntry {
            connection_id: server.id,
            text: "drop table orders".into(),
            executed_at: std::time::UNIX_EPOCH,
            elapsed: Duration::from_millis(4),
            succeeded: false,
        }]),
    });
    h.sent();
    h.press_on("drop table orders, failed");
    assert_eq!(h.text(), "drop table orders");
    assert!(
        h.sent()
            .iter()
            .all(|c| !matches!(c, Command::Execute { .. }))
    );
}

#[gpui_kit::test]
fn an_input_method_composes_without_the_popup_taking_its_keys(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    h.connected();
    h.type_text("select '");
    let workbench = h.workbench.clone();
    let editor = h.window_update(|_, cx| workbench.read(cx).editor_state(cx).expect("editor"));
    h.window_update(|window, cx| {
        let bounds = window.find_by_label("SQL editor").bounds();
        let handler = gpui_kit::ElementInputHandler::new(bounds, editor.clone());
        let mut input = TestInput::new(handler, window);
        input.compose_text(None, "ni", None, cx);
        input.compose_text(None, "に", None, cx);
    });
    h.draw();
    assert!(!h.shows_id("completion"));
    h.window_update(|window, cx| {
        let bounds = window.find_by_label("SQL editor").bounds();
        let handler = gpui_kit::ElementInputHandler::new(bounds, editor.clone());
        TestInput::new(handler, window).commit_text("日本", cx);
    });
    h.draw();
    assert_eq!(h.text(), "select '日本'");
}

#[gpui_kit::test]
fn a_result_of_the_typed_statement_is_shown(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx);
    let server = h.connected();
    h.type_text("select * from customers");
    h.key("escape");
    h.click("run-query");
    let sent = h.sent();
    assert!(
        sent.iter()
            .any(|c| matches!(c, Command::Execute { text, .. }
            if text == "select * from customers")),
        "{sent:?}"
    );
    assert!(h.shows("Running..."));
    h.click("cancel-query");
    let sent = h.sent();
    assert!(
        sent.iter()
            .any(|c| matches!(c, Command::Cancel { tab, .. } if *tab == server.tab)),
        "{sent:?}"
    );
    h.event(Event::QueryFinished {
        tab: server.tab,
        result: Ok(customers()),
    });
    assert!(h.shows("Olivia"));
}
