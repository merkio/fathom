//! The rules shared by the desktop front ends: the explorer tree, keys in the editor, dialog
//! order and what shortcuts do.

use super::*;
use crate::keymap::Action;
use crate::presenter::{Dialog, EditorKey, ExplorerCommand, ExplorerKey, ExplorerKind, Features};

fn find<'a>(
    items: &'a [crate::presenter::ExplorerItem],
    label: &str,
) -> Option<&'a crate::presenter::ExplorerItem> {
    items.iter().find_map(|i| {
        if i.label == label {
            Some(i)
        } else {
            find(&i.children, label)
        }
    })
}

#[test]
fn the_tree_lists_instances_and_connecting_is_one_activation() {
    let mut p = presenter();
    let profile = profile();
    let id = profile.id;
    p.handle(Event::Connections(Ok(vec![profile])));
    let tree = p.explorer_tree();
    assert_eq!(tree.len(), 1);
    assert!(!tree[0].expandable);
    assert_eq!(
        tree[0].detail.as_deref(),
        Some("postgres \u{00B7} Disconnected")
    );
    p.activate_explorer(&tree[0]);
    assert!(matches!(p.take_commands().as_slice(), [Command::Connect(c)] if *c == id));
    assert!(matches!(
        p.explorer_tree()[0].kind,
        ExplorerKind::Instance {
            connecting: true,
            ..
        }
    ));
}

#[test]
fn opening_a_table_from_the_tree_writes_its_select_and_runs_nothing() {
    let (mut p, _, tab) = with_schema();
    let tree = p.explorer_tree();
    let table = find(&tree, "customers").expect("table listed").clone();
    p.activate_explorer(&table);
    assert!(p.take_commands().is_empty());
    let text = &p.tabs.iter().find(|t| t.id == tab).expect("tab").text;
    assert!(text.starts_with("SELECT * FROM"), "{text}");
    assert!(matches!(
        find(&p.explorer_tree(), "customers").map(|i| &i.kind),
        Some(ExplorerKind::Table { selected: true, .. })
    ));
}

#[test]
fn searching_filters_tables_and_folding_is_remembered() {
    let (mut p, _, _) = with_schema();
    p.explorer_filter = " CUST ".into();
    assert!(find(&p.explorer_tree(), "customers").is_some());
    p.explorer_filter = "nothing".into();
    assert!(find(&p.explorer_tree(), "customers").is_none());
    p.explorer_filter.clear();
    let tree = p.explorer_tree();
    let instance = tree[0].clone();
    assert!(instance.expanded);
    p.activate_explorer(&instance);
    assert!(!p.explorer_tree()[0].expanded);
}

#[test]
fn a_declared_connection_offers_no_editing_and_a_saved_one_asks_before_deleting() {
    let mut p = presenter();
    let mut declared = profile();
    declared.options.insert("declared".into(), "true".into());
    let saved = profile();
    let (declared_id, saved_id) = (declared.id, saved.id);
    p.handle(Event::Connections(Ok(vec![declared, saved])));
    let labels = |p: &Presenter, id| -> Vec<String> {
        p.explorer_menu(&ExplorerKey::Instance(id))
            .iter()
            .map(|e| e.label.to_string())
            .collect()
    };
    assert_eq!(
        labels(&p, declared_id),
        ["Connect", "Restore a backup...", "Declared in fathom.toml"]
    );
    assert_eq!(
        labels(&p, saved_id),
        ["Connect", "Restore a backup...", "Edit...", "Delete"]
    );
    p.run_explorer(ExplorerCommand::Delete(saved_id));
    assert!(p.take_commands().is_empty());
    assert_eq!(p.top_dialog(), Some(Dialog::DeleteConnection));
}

#[test]
fn escape_closes_only_the_dialog_on_top() {
    let mut p = presenter();
    p.new_connection_form();
    p.open_instances(None);
    p.open_palette();
    assert_eq!(
        p.dialogs(),
        [Dialog::Instances, Dialog::ConnectionForm, Dialog::Palette]
    );
    p.close_dialog(Dialog::Palette);
    assert_eq!(p.top_dialog(), Some(Dialog::ConnectionForm));
}

#[test]
fn a_shortcut_does_not_run_the_statement_behind_a_dialog() {
    let (mut p, _, _, tab) = connected();
    p.tab_mut(tab).expect("tab").text = "select 1".into();
    p.open_palette();
    p.perform(Action::RunQuery);
    assert!(p.take_commands().is_empty());
    p.close_palette();
    p.perform(Action::RunQuery);
    assert!(matches!(
        p.take_commands().as_slice(),
        [Command::Execute { .. }]
    ));
}

#[test]
fn the_list_of_jobs_does_not_hold_back_the_run_shortcut() {
    let (mut p, _, _, tab) = connected();
    p.tab_mut(tab).expect("tab").text = "select 1".into();
    p.jobs_open = true;
    assert_eq!(p.top_dialog(), Some(Dialog::Jobs));
    p.perform(Action::RunQuery);
    assert!(matches!(
        p.take_commands().as_slice(),
        [Command::Execute { .. }]
    ));
}

#[test]
fn parts_a_front_end_does_not_draw_are_not_offered() {
    let mut p = presenter();
    p.features = Features {
        export: false,
        storage: false,
        backup: false,
        ai: false,
        settings: false,
    };
    p.open_palette();
    p.set_palette_query("a".into());
    let titles: Vec<String> = p.palette_items().iter().map(|i| i.title.clone()).collect();
    assert!(!titles.is_empty());
    for hidden in [
        "Export results...",
        "Export jobs",
        "Save to storage...",
        "Storage connections",
        "Back up databases...",
        "Backup history",
        "Inline AI",
    ] {
        assert!(!titles.iter().any(|t| t == hidden), "{hidden}");
    }
    assert!(
        p.actions()
            .all(|a| a != Action::ExportData && a != Action::AskAi)
    );
    p.close_palette();
    p.perform(Action::ExportData);
    assert!(!p.export.dialog_open);
}

#[test]
fn keys_drive_the_popup_before_the_text() {
    let (mut p, _, tab) = with_schema();
    let text = "select * from cus";
    p.tab_mut(tab).expect("tab").text = text.into();
    let end = text.len();
    assert!(!p.popup(tab, end).is_empty());
    // Enter is a new line until the user asks for a suggestion.
    assert_eq!(p.editor_key(tab, end, EditorKey::Enter), None);
    assert!(p.editor_key(tab, end, EditorKey::Down).is_some());
    let effect = p.editor_key(tab, end, EditorKey::Enter).expect("accepts");
    assert!(effect.select.is_some());
    assert_ne!(p.tabs[0].text, text);
    // Closed popup: every key is the editor's again.
    let len = p.tabs[0].text.len();
    assert_eq!(p.editor_key(tab, len, EditorKey::Down), None);
}

#[test]
fn a_new_result_has_a_new_revision() {
    let (mut p, _, _, tab) = connected();
    p.tab_mut(tab).expect("tab").text = "select 1".into();
    let before = p.tabs[0].result_revision;
    p.run(tab);
    p.handle(Event::QueryFinished {
        tab,
        result: Ok(result(1)),
    });
    assert_eq!(p.tabs[0].result_revision, before + 1);
}

#[test]
fn quitting_saves_what_the_timer_has_not_yet() {
    let (mut p, id, _, tab) = connected();
    p.handle(Event::Tabs {
        connection: id,
        result: Ok(Vec::new()),
    });
    let start = std::time::Instant::now();
    p.tab_mut(tab).expect("tab").text = "select 1".into();
    assert_eq!(p.take_commands_at(start).len(), 1);
    p.tab_mut(tab).expect("tab").text = "select 2".into();
    assert!(p.take_commands_at(start).is_empty(), "not yet due");
    p.flush_tabs();
    assert!(matches!(
        p.take_commands().as_slice(),
        [Command::SaveTabs { tabs, .. }] if tabs[0].text == "select 2"
    ));
}
