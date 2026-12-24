use super::*;

#[test]
fn saving_an_unnamed_query_asks_for_a_name_and_sends_nothing_yet() {
    let (mut p, _) = with_text("select 1");
    p.save_current();
    assert_eq!(p.save_dialog.as_ref().map(|d| d.name.as_str()), Some(""));
    assert!(saved_cmd(&mut p).is_none());
    p.confirm_save();
    assert!(saved_cmd(&mut p).is_none(), "an empty name is not sent");
    assert!(matches!(&p.status, Some(Status::Error(m)) if m.contains("name")));
    p.set_save_name("  customers  ".into());
    p.confirm_save();
    let (id, name, text) = saved_cmd(&mut p).expect("save command");
    assert_eq!(
        (id, name.as_str(), text.as_str()),
        (None, "  customers  ", "select 1")
    );
}

#[test]
fn nothing_to_save_is_refused() {
    let (mut p, _) = with_text("  ");
    p.save_current();
    assert!(p.save_dialog.is_none());
    assert!(matches!(&p.status, Some(Status::Error(m)) if m.contains("no SQL")));
}

#[test]
fn a_successful_save_links_the_tab_names_it_and_closes_the_dialog() {
    let (mut p, tab) = with_text("select 1");
    p.save_current();
    p.set_save_name("customers".into());
    p.confirm_save();
    let q = saved_query("customers", "select 1", None);
    p.handle(Event::QuerySaved {
        tab,
        result: Ok(q.clone()),
    });
    assert!(p.save_dialog.is_none());
    assert_eq!(p.saved, vec![q.clone()]);
    let t = p.tabs.iter().find(|t| t.id == tab).expect("tab");
    assert_eq!((t.saved, t.title.as_str()), (Some(q.id), "customers"));
    assert!(!p.is_dirty(tab));
    assert!(matches!(&p.status, Some(Status::Info(m)) if m.contains("customers")));
}

#[test]
fn a_failed_save_keeps_the_dialog_open_for_another_name() {
    let (mut p, tab) = with_text("select 1");
    p.save_current();
    p.set_save_name("taken".into());
    p.handle(Event::QuerySaved {
        tab,
        result: Err("A saved query named `taken` already exists.".into()),
    });
    assert!(p.save_dialog.is_some());
    assert!(matches!(&p.status, Some(Status::Error(m)) if m.contains("already exists")));
}

#[test]
fn saving_a_linked_tab_updates_in_place_and_edits_show_as_unsaved() {
    let (mut p, tab) = with_text("select 1");
    let q = saved_query("report", "select 1", None);
    p.handle(Event::SavedQueries(Ok(vec![q.clone()])));
    p.open_saved(q.id);
    let linked = p.selected.expect("tab");
    assert_ne!(linked, tab, "opened in its own tab");
    assert_eq!(
        p.tabs
            .iter()
            .find(|t| t.id == linked)
            .map(|t| t.text.clone()),
        Some("select 1".into())
    );
    assert!(!p.is_dirty(linked));
    p.tab_mut(linked).expect("tab").text = "select 2".into();
    assert!(p.is_dirty(linked));
    p.save_current();
    assert!(p.save_dialog.is_none(), "no name is asked for an update");
    let (id, name, text) = saved_cmd(&mut p).expect("save command");
    assert_eq!(
        (id, name.as_str(), text.as_str()),
        (Some(q.id), "report", "select 2")
    );
}

#[test]
fn save_as_makes_a_new_copy() {
    let (mut p, _) = with_text("select 1");
    let q = saved_query("report", "select 1", None);
    p.handle(Event::SavedQueries(Ok(vec![q.clone()])));
    p.open_saved(q.id);
    p.open_save_dialog(true);
    assert_eq!(
        p.save_dialog.as_ref().map(|d| d.name.as_str()),
        Some("report")
    );
    p.set_save_name("report copy".into());
    p.confirm_save();
    let (id, name, _) = saved_cmd(&mut p).expect("save command");
    assert_eq!((id, name.as_str()), (None, "report copy"));
}

#[test]
fn opening_prefers_the_queries_own_connection_and_never_runs_it() {
    let (mut p, id, session, tab) = connected();
    let q = saved_query("report", "select 1", Some(id));
    p.handle(Event::SavedQueries(Ok(vec![q.clone()])));
    p.take_commands();
    p.open_saved(q.id);
    let opened = p.selected.expect("tab");
    assert_ne!(opened, tab);
    assert_eq!(
        p.tabs
            .iter()
            .find(|t| t.id == opened)
            .and_then(|t| t.session),
        Some(session)
    );
    assert!(
        !p.take_commands()
            .iter()
            .any(|c| matches!(c, Command::Execute { .. })),
        "opening must not execute anything"
    );
    // Opening it again selects the tab that already shows it.
    p.select_tab(tab);
    p.open_saved(q.id);
    assert_eq!(p.selected, Some(opened));
    assert_eq!(p.tabs.len(), 2);
}

#[test]
fn opening_without_any_connection_explains_what_to_do() {
    let mut p = presenter();
    let q = saved_query("report", "select 1", None);
    p.handle(Event::SavedQueries(Ok(vec![q.clone()])));
    p.open_saved(q.id);
    assert!(p.tabs.is_empty());
    assert!(matches!(&p.status, Some(Status::Error(m)) if m.contains("Connect")));
}

#[test]
fn deleting_needs_a_confirmation_and_leaves_open_tabs_unlinked() {
    let (mut p, _) = with_text("select 1");
    let q = saved_query("report", "select 1", None);
    p.handle(Event::SavedQueries(Ok(vec![q.clone()])));
    p.open_saved(q.id);
    let linked = p.selected.expect("tab");
    p.take_commands();
    p.request_delete_saved(q.id);
    assert!(p.take_commands().is_empty(), "asking is not deleting");
    p.cancel_delete_saved();
    p.confirm_delete_saved();
    assert!(
        p.take_commands().is_empty(),
        "a cancelled request deletes nothing"
    );
    p.request_delete_saved(q.id);
    p.confirm_delete_saved();
    assert!(matches!(p.take_commands().as_slice(), [Command::DeleteSavedQuery(id)] if *id == q.id));
    p.handle(Event::SavedQueries(Ok(vec![])));
    let t = p.tabs.iter().find(|t| t.id == linked).expect("tab stays");
    assert_eq!(t.saved, None);
    assert_eq!(t.text, "select 1", "the text is not lost");
}

#[test]
fn the_palette_finds_saved_queries_by_name_and_opens_them() {
    let (mut p, _) = with_text("select 1");
    let q = saved_query("Revenue by month", "select sum(x)\nfrom t", None);
    p.handle(Event::SavedQueries(Ok(vec![q.clone()])));
    p.open_palette();
    p.set_palette_query("revenue".into());
    let items = p.palette_items();
    let hit = items
        .iter()
        .find(|i| i.section == "Saved queries")
        .expect("saved hit");
    assert_eq!(
        (hit.title.as_str(), hit.subtitle.as_str()),
        ("Revenue by month", "select sum(x)")
    );
    p.palette_accept();
    assert_eq!(p.tabs.iter().filter(|t| t.saved == Some(q.id)).count(), 1);
}

#[test]
fn a_failed_load_is_reported_and_keeps_the_old_list() {
    let mut p = presenter();
    let q = saved_query("a", "select 1", None);
    p.handle(Event::SavedQueries(Ok(vec![q.clone()])));
    p.handle(Event::SavedQueries(Err("disk".into())));
    assert_eq!(p.saved, vec![q]);
    assert!(matches!(&p.status, Some(Status::Error(m)) if m.contains("disk")));
}
