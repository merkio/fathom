use super::*;

#[test]
fn the_palette_lists_nothing_until_opened_and_closes_cleanly() {
    let mut p = presenter();
    assert!(p.palette_items().is_empty());
    p.open_palette();
    assert!(titles(&p).contains(&"Enter focus mode".to_owned()));
    p.close_palette();
    assert!(p.palette.is_none() && p.palette_items().is_empty());
}

#[test]
fn the_query_filters_by_every_word_case_insensitively() {
    let mut p = presenter();
    p.open_palette();
    p.set_palette_query("THEME dark".into());
    assert_eq!(titles(&p), ["Theme: dark"]);
    p.set_palette_query("nothing matches this".into());
    assert!(p.palette_items().is_empty());
}

#[test]
fn switches_report_their_current_state() {
    let mut p = presenter();
    p.open_palette();
    let toggle = |p: &Presenter, title: &str| {
        p.palette_items()
            .into_iter()
            .find(|i| i.title == title)
            .and_then(|i| i.toggle)
    };
    assert_eq!(toggle(&p, "Explorer"), Some(true));
    assert_eq!(toggle(&p, "Inline AI"), Some(false), "off by default");
    assert_eq!(toggle(&p, "Theme: follow the system"), Some(true));
    assert_eq!(toggle(&p, "Theme: dark"), Some(false));
}

#[test]
fn running_a_toggle_flips_it_saves_it_and_closes_the_palette() {
    let mut p = presenter();
    p.open_palette();
    p.run_palette(PaletteAction::ToggleExplorer);
    assert!(!p.prefs.explorer && p.palette.is_none());
    assert!(matches!(
        p.take_commands().as_slice(),
        [Command::SaveUiPrefs(prefs)] if !prefs.explorer
    ));
}

#[test]
fn focus_mode_hides_the_explorer_and_side_panel_but_not_the_results() {
    let mut p = presenter();
    p.run_palette(PaletteAction::FocusMode);
    assert!(!p.prefs.explorer && !p.prefs.side_panel && p.prefs.results);
    assert_eq!(p.take_commands().len(), 1, "one save for the whole change");
    // Already in focus mode: nothing to save.
    p.run_palette(PaletteAction::FocusMode);
    assert!(p.take_commands().is_empty());
}

#[test]
fn reset_layout_restores_the_default_panels_and_keeps_the_theme() {
    let mut p = presenter();
    p.prefs.explorer = false;
    p.prefs.side_panel = true;
    p.prefs.theme = ThemePreference::Dark;
    p.take_commands();
    p.run_palette(PaletteAction::ResetLayout);
    assert!(p.prefs.explorer && p.prefs.results && !p.prefs.side_panel);
    assert_eq!(p.prefs.theme, ThemePreference::Dark);
    assert_eq!(p.take_commands().len(), 1);
    // Already default: nothing to save.
    p.run_palette(PaletteAction::ResetLayout);
    assert!(p.take_commands().is_empty());
}

#[test]
fn palette_hints_follow_the_configured_keymap() {
    use crate::keymap::{Action, Keymap};
    let mut p = presenter();
    let overrides = [("save_query".to_owned(), vec!["F2".to_owned()])].into();
    p.set_keymap(Keymap::with_overrides(&overrides));
    p.open_palette();
    let save = p
        .palette_items()
        .into_iter()
        .find(|i| i.action == PaletteAction::SaveQuery)
        .expect("save item");
    assert_eq!(save.shortcut.as_deref(), Some("F2"));
    assert_eq!(p.keymap.hint(Action::SaveQuery).as_deref(), Some("F2"));
    p.run_palette(PaletteAction::KeyboardShortcuts);
    assert!(p.shortcuts_dialog);
}

#[test]
fn the_inline_ai_switch_goes_through_the_existing_setting() {
    let mut p = presenter();
    p.run_palette(PaletteAction::ToggleInlineAi);
    assert!(p.inline.settings.enabled);
    assert!(matches!(
        p.take_commands().as_slice(),
        [Command::SaveInlineSettings(s)] if s.enabled
    ));
}

#[test]
fn tables_only_appear_for_a_query_and_open_an_unexecuted_select() {
    let (mut p, session, _) = with_schema();
    p.open_palette();
    assert!(
        !p.palette_items().iter().any(|i| i.section == "Tables"),
        "an empty query lists commands only"
    );
    p.set_palette_query("custom".into());
    let items = p.palette_items();
    assert_eq!(items.len(), 1, "{items:?}");
    assert_eq!(
        items[0].action,
        PaletteAction::OpenTable {
            session,
            schema: "public".into(),
            table: "customers".into()
        }
    );
    p.take_commands();
    p.palette_accept();
    assert_eq!(
        p.tabs.len(),
        1,
        "the empty editor of that instance is reused"
    );
    let text = p.selected_tab().map(|t| t.text.clone()).unwrap_or_default();
    assert_eq!(text, "SELECT * FROM \"public\".\"customers\" LIMIT 100;");
    assert!(
        !p.take_commands()
            .iter()
            .any(|c| matches!(c, Command::Execute { .. })),
        "opening a table must not run anything"
    );
}

#[test]
fn the_highlight_wraps_and_resets_when_the_query_changes() {
    let mut p = presenter();
    p.open_palette();
    let n = p.palette_items().len();
    p.palette_move(-1);
    assert_eq!(p.palette.as_ref().map(|s| s.selected), Some(n - 1));
    p.palette_move(1);
    assert_eq!(p.palette.as_ref().map(|s| s.selected), Some(0));
    p.palette_move(2);
    p.set_palette_query("theme".into());
    assert_eq!(p.palette.as_ref().map(|s| s.selected), Some(0));
}

#[test]
fn accepting_runs_the_highlighted_item() {
    let mut p = presenter();
    p.open_palette();
    p.set_palette_query("theme dark".into());
    p.palette_accept();
    assert_eq!(p.prefs.theme, ThemePreference::Dark);
    assert!(p.palette.is_none());
}

#[test]
fn new_query_needs_an_open_connection() {
    let mut p = presenter();
    p.run_palette(PaletteAction::NewQuery);
    assert!(p.tabs.is_empty());
    let (mut p, _, _, _) = connected();
    let before = p.tabs.len();
    p.run_palette(PaletteAction::NewQuery);
    assert_eq!(p.tabs.len(), before + 1);
}
