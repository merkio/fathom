//! The editor's rules: when the popup shows, what Enter and Tab do, snippets, underlines.

use super::*;
use crate::presenter::SCHEMA_LOADING;
use sql_tools::DiagnosticKind;

fn typed(p: &mut Presenter, tab: TabId, text: &str) -> usize {
    p.tab_mut(tab).expect("tab").text = text.into();
    text.len()
}

fn text(p: &Presenter, tab: TabId) -> String {
    p.tabs
        .iter()
        .find(|t| t.id == tab)
        .map(|t| t.text.clone())
        .unwrap_or_default()
}

fn pick(p: &mut Presenter, tab: TabId, cursor: usize, label: &str) -> Suggestion {
    p.popup(tab, cursor)
        .into_iter()
        .find(|s| s.display() == label)
        .expect("suggestion")
}

#[test]
fn enter_accepts_only_what_was_asked_for() {
    let (mut p, _, tab) = with_schema();
    let at = typed(&mut p, tab, "SELECT * FROM cu");
    assert!(!p.popup(tab, at).is_empty());
    assert!(
        !p.enter_accepts(tab, at),
        "typing alone: Enter is a new line"
    );
    // Moving the highlight asks for it, until the text changes.
    let n = p.popup(tab, at).len();
    p.move_selection(tab, 1, n);
    assert!(p.enter_accepts(tab, at));
    let at = typed(&mut p, tab, "SELECT * FROM cus");
    p.popup(tab, at);
    assert!(!p.enter_accepts(tab, at));
    // So does Ctrl+Space.
    p.request_popup(tab, at);
    assert!(p.enter_accepts(tab, at));
    assert!(!p.enter_accepts(tab, at - 1));
}

#[test]
fn no_popup_right_after_a_completed_word_unless_requested() {
    let (mut p, _, tab) = with_schema();
    for sql in [
        "SELECT * FROM customers",
        "select",
        "SELECT * FROM customers WHERE email",
        "SELECT count",
        "SELECT * FROM customers ",
        "SELECT 1",
        "SELECT 'cu",
        "-- cu",
    ] {
        let at = typed(&mut p, tab, sql);
        assert!(p.popup(tab, at).is_empty(), "{sql}");
    }
    let at = typed(&mut p, tab, "SELECT * FROM customers");
    p.request_popup(tab, at);
    assert!(!p.popup(tab, at).is_empty());
}

#[test]
fn star_is_expanded_only_on_request() {
    let (mut p, _, tab) = with_schema();
    typed(&mut p, tab, "SELECT * FROM customers");
    let is_expansion = |s: &Suggestion| s.kind == SuggestionKind::Expand;
    assert!(!p.popup(tab, 8).iter().any(is_expansion));
    p.request_popup(tab, 8);
    let s = p.popup(tab, 8).into_iter().find(|s| is_expansion(s));
    p.accept_suggestion(tab, &s.expect("expansion"));
    assert_eq!(text(&p, tab), "SELECT email FROM customers");
}

#[test]
fn a_snippet_is_filled_in_stop_by_stop() {
    let (mut p, _, tab) = with_schema();
    let at = typed(&mut p, tab, "sel");
    let snippet = pick(&mut p, tab, at, "sel");
    let cursor = p.accept_suggestion(tab, &snippet).expect("accepted");
    assert_eq!(text(&p, tab), "select * from table_name");
    let first = p.placeholder(tab).expect("first stop");
    assert_eq!(&text(&p, tab)[first.clone()], "table_name");
    assert_eq!(cursor, first.end);

    // Typing replaces the selection; the later stops follow.
    typed(&mut p, tab, "select * from cust");
    p.sync_placeholders(tab, 18);
    assert_eq!(p.placeholder(tab), Some(14..18));
    // Accepting a completion inside a stop keeps the snippet going.
    let s = pick(&mut p, tab, 18, "customers c");
    p.accept_suggestion(tab, &s);
    assert_eq!(text(&p, tab), "select * from customers c");
    assert_eq!(p.placeholder(tab), Some(14..25));

    let next = p.next_placeholder(tab, false).expect("columns");
    assert_eq!(&text(&p, tab)[next], "*");
    assert_eq!(p.next_placeholder(tab, true), Some(14..25), "Shift+Tab");
    p.next_placeholder(tab, false);
    // The last Tab goes to the end and leaves the snippet.
    assert_eq!(p.next_placeholder(tab, false), Some(25..25));
    assert_eq!(p.placeholder(tab), None);
    assert_eq!(p.next_placeholder(tab, false), None);
}

#[test]
fn leaving_the_placeholders_ends_the_snippet() {
    let (mut p, _, tab) = with_schema();
    for leave in ["cursor", "edit", "escape"] {
        let at = typed(&mut p, tab, "sel");
        let snippet = pick(&mut p, tab, at, "sel");
        p.accept_suggestion(tab, &snippet);
        assert!(!p.placeholders(tab).is_empty());
        match leave {
            "cursor" => p.sync_placeholders(tab, 0),
            "edit" => {
                typed(&mut p, tab, "SELECT * from table_name");
                p.sync_placeholders(tab, 6);
            }
            _ => p.cancel_placeholders(tab),
        }
        assert_eq!(p.placeholder(tab), None, "{leave}");
    }
}

#[test]
fn inline_suggestions_wait_while_a_snippet_is_filled_in() {
    let (mut p, tab) = inline_ready(inline_on(), "sel");
    let snippet = pick(&mut p, tab, 3, "sel");
    p.accept_suggestion(tab, &snippet);
    let start = Instant::now();
    let cursor = p.placeholder(tab).expect("stop").end;
    for at in [start, start + Duration::from_secs(1)] {
        p.inline_tick(at, tab, cursor, true, false);
    }
    assert!(
        !p.take_commands()
            .iter()
            .any(|c| matches!(c, Command::InlineSuggest { .. }))
    );
}

#[test]
fn the_loading_hint_comes_with_what_needs_no_schema() {
    let (mut p, _, _, tab) = connected();
    let at = typed(&mut p, tab, "sel");
    assert!(p.popup(tab, at).iter().any(|s| s.text == "select"));
    assert_eq!(p.popup_hint(tab, at), Some(SCHEMA_LOADING));
    assert_eq!(p.popup_hint(tab, 0), None);
    let (mut p, _, tab) = with_schema();
    let at = typed(&mut p, tab, "sel");
    assert_eq!(p.popup_hint(tab, at), None);
}

#[test]
fn unknown_names_are_reported_unless_switched_off_or_loading() {
    let (mut p, session, tab) = with_schema();
    typed(&mut p, tab, "SELECT emial FROM customers");
    let found = p.diagnostics(tab, 0);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].kind, DiagnosticKind::UnknownColumn);
    assert_eq!(found[0].suggestions, ["email"]);

    p.toggle_diagnostics();
    assert!(matches!(
        p.take_commands().as_slice(),
        [Command::SaveUiPrefs(prefs)] if !prefs.diagnostics
    ));
    assert!(p.diagnostics(tab, 0).is_empty());
    p.toggle_diagnostics();
    assert_eq!(p.diagnostics(tab, 0).len(), 1);

    // A reload: the schema may be out of date, so nothing is said.
    p.refresh_schema(session);
    assert!(p.diagnostics(tab, 0).is_empty());
}

#[test]
fn temporary_tables_made_in_the_session_are_not_unknown() {
    let (mut p, _, tab) = with_schema();
    typed(&mut p, tab, "CREATE TEMPORARY TABLE scratch (x int)");
    p.run(tab);
    p.handle(Event::QueryFinished {
        tab,
        result: Ok(result(0)),
    });
    p.handle(Event::Schema {
        session: SessionId(1),
        result: Ok(schema()),
    });
    typed(&mut p, tab, "SELECT * FROM scratch");
    assert!(p.diagnostics(tab, 0).is_empty());
    typed(&mut p, tab, "SELECT * FROM other");
    assert_eq!(p.diagnostics(tab, 0).len(), 1);
}

#[test]
fn changing_the_search_path_reloads_the_schema() {
    let (mut p, session, tab) = with_schema();
    typed(&mut p, tab, "SET search_path TO audit");
    p.run(tab);
    p.take_commands();
    p.handle(Event::QueryFinished {
        tab,
        result: Ok(result(0)),
    });
    assert!(
        p.take_commands()
            .iter()
            .any(|c| matches!(c, Command::LoadSchema(s) if *s == session))
    );
}

#[test]
fn table_aliases_follow_the_setting() {
    let (mut p, _, tab) = with_schema();
    let at = typed(&mut p, tab, "SELECT * FROM cu");
    assert_eq!(p.popup(tab, at)[0].text, "customers c");
    p.toggle_table_aliases();
    assert_eq!(p.popup(tab, at)[0].text, "customers");
}

#[test]
fn signature_help_follows_the_cursor_and_escape_hides_it() {
    let (mut p, _, tab) = with_schema();
    let at = typed(&mut p, tab, "SELECT max(");
    assert!(p.signature_help(tab, at).is_some());
    p.dismiss_popup(tab, at);
    assert!(p.signature_help(tab, at).is_none());
}

#[test]
fn an_accepted_word_does_not_reopen_the_popup() {
    let (mut p, _, tab) = with_schema();
    let at = typed(&mut p, tab, "SELECT * FROM cu");
    let s = p.popup(tab, at).remove(0);
    let at = p.accept_suggestion(tab, &s).expect("accepted");
    assert_eq!(text(&p, tab), "SELECT * FROM customers c");
    assert!(p.popup(tab, at).is_empty());
    // A schema name ends in a dot: there is more to choose, so the popup stays.
    let at = typed(&mut p, tab, "SELECT * FROM pub");
    let dot = Suggestion::new(
        14..at,
        "public.",
        SuggestionKind::Schema,
        SuggestionSource::Local,
    );
    let at = p.accept_suggestion(tab, &dot).expect("accepted");
    assert!(!p.popup(tab, at).is_empty());
}

#[test]
fn an_untouched_placeholder_keeps_the_popup_away_from_tab() {
    let (mut p, _, tab) = with_schema();
    let at = typed(&mut p, tab, "cte");
    let snippet = pick(&mut p, tab, at, "cte");
    // The first stop, `name`, would otherwise match things.
    let cursor = p.accept_suggestion(tab, &snippet).expect("accepted");
    assert!(p.popup(tab, cursor).is_empty());
    p.request_popup(tab, cursor);
    p.popup(tab, cursor);
}
