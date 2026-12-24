use application::ports::{Listing, StoredFile};

use super::*;

fn with_storage() -> (Presenter, TabId) {
    let (mut p, tab) = ai_ready();
    p.handle(Event::Destinations {
        items: destinations(),
        problems: vec![],
        kinds: vec![],
    });
    p.take_commands();
    (p, tab)
}

fn listing(paths: &[&str]) -> Listing {
    Listing {
        files: paths
            .iter()
            .map(|p| StoredFile {
                path: (*p).into(),
                size: 1,
                modified: None,
            })
            .collect(),
        truncated: false,
    }
}

fn browsing(paths: &[&str]) -> (Presenter, TabId) {
    let (mut p, tab) = with_storage();
    p.open_script_browser();
    p.take_commands();
    p.handle(Event::Scripts {
        destination: "Local exports".into(),
        result: Ok(listing(paths)),
    });
    (p, tab)
}

#[test]
fn saving_sends_the_editor_text_and_needs_some() {
    let (mut p, tab) = with_storage();
    p.open_save_script();
    assert!(p.scripts.is_none(), "nothing to save");
    p.tab_mut(tab).expect("tab").text = "select 1".into();
    p.open_save_script();
    let dialog = p.scripts.as_mut().expect("dialog");
    assert_eq!(dialog.mode, ScriptMode::Save);
    assert_eq!(dialog.name, "", "a numbered tab title is not a name");
    dialog.folder = "reports".into();
    dialog.name = "daily".into();
    p.save_script();
    p.save_script();
    let cmds = p.take_commands();
    assert!(matches!(
        cmds.as_slice(),
        [Command::SaveScript { destination, folder, name, text }]
            if destination == "Local exports" && folder == "reports" && name == "daily"
                && text == "select 1"
    ));
    p.handle(Event::ScriptSaved(Err("`daily.sql` already exists".into())));
    let dialog = p.scripts.as_ref().expect("stays open");
    assert!(!dialog.busy);
    assert!(
        dialog
            .error
            .as_deref()
            .is_some_and(|e| e.contains("exists"))
    );
    p.save_script();
    assert_eq!(p.take_commands().len(), 1);
    p.handle(Event::ScriptSaved(Ok("/data/reports/daily.sql".into())));
    assert!(p.scripts.is_none());
    assert!(matches!(&p.status, Some(Status::Info(m)) if m.contains("daily.sql")));
}

#[test]
fn browsing_lists_the_destination_and_ignores_answers_for_another() {
    let (mut p, _) = with_storage();
    p.open_script_browser();
    assert!(matches!(
        p.take_commands().as_slice(),
        [Command::ListScripts(d)] if d == "Local exports"
    ));
    p.choose_script_destination("Analytics archive");
    assert_eq!(p.take_commands().len(), 1);
    p.handle(Event::Scripts {
        destination: "Local exports".into(),
        result: Ok(listing(&["old.sql"])),
    });
    assert!(p.script_files().is_empty(), "a late answer is ignored");
    p.handle(Event::Scripts {
        destination: "Analytics archive".into(),
        result: Ok(listing(&["a/Daily.sql", "b.sql"])),
    });
    assert_eq!(p.script_files().len(), 2);
    p.scripts.as_mut().expect("dialog").filter = "daily".into();
    assert_eq!(p.script_files()[0].path, "a/Daily.sql");
}

#[test]
fn an_opened_script_fills_a_new_tab_and_is_not_run() {
    let (mut p, first) = browsing(&["reports/daily.sql"]);
    p.open_script("reports/daily.sql");
    p.open_script("reports/daily.sql");
    assert!(matches!(
        p.take_commands().as_slice(),
        [Command::OpenScript { path, .. }] if path == "reports/daily.sql"
    ));
    p.handle(Event::ScriptOpened {
        destination: "Local exports".into(),
        path: "reports/daily.sql".into(),
        result: Ok("delete from t".into()),
    });
    assert!(p.scripts.is_none());
    let tab = p.selected_tab().expect("tab");
    assert_ne!(tab.id, first);
    assert_eq!(
        (tab.title.as_str(), tab.text.as_str()),
        ("daily.sql", "delete from t")
    );
    assert!(matches!(tab.state, TabState::Idle));
    assert!(
        !p.take_commands()
            .iter()
            .any(|c| matches!(c, Command::Execute { .. })),
        "opening never runs a script"
    );
}

#[test]
fn a_script_that_cannot_be_opened_says_why_and_a_closed_dialog_opens_nothing() {
    let (mut p, _) = browsing(&["big.sql"]);
    let tabs = p.tabs.len();
    p.open_script("big.sql");
    p.handle(Event::ScriptOpened {
        destination: "Local exports".into(),
        path: "big.sql".into(),
        result: Err("`big.sql` is larger than 1024 KiB".into()),
    });
    let dialog = p.scripts.as_ref().expect("stays open");
    assert!(
        dialog
            .error
            .as_deref()
            .is_some_and(|e| e.contains("larger"))
    );
    assert!(!dialog.busy);

    p.open_script("big.sql");
    p.close_scripts();
    p.handle(Event::ScriptOpened {
        destination: "Local exports".into(),
        path: "big.sql".into(),
        result: Ok("select 1".into()),
    });
    assert_eq!(p.tabs.len(), tabs);
}

#[test]
fn deleting_a_script_needs_confirmation() {
    let (mut p, _) = browsing(&["a.sql", "b.sql"]);
    p.confirm_delete_script();
    p.request_delete_script("a.sql");
    assert!(p.take_commands().is_empty(), "asking deletes nothing");
    p.cancel_delete_script();
    p.confirm_delete_script();
    assert!(p.take_commands().is_empty());
    p.request_delete_script("a.sql");
    p.confirm_delete_script();
    assert!(matches!(
        p.take_commands().as_slice(),
        [Command::DeleteScript { path, .. }] if path == "a.sql"
    ));
    p.handle(Event::ScriptDeleted {
        destination: "Local exports".into(),
        path: "a.sql".into(),
        result: Ok(()),
    });
    assert_eq!(p.script_files().len(), 1);
}

#[test]
fn the_palette_offers_scripts_and_jobs() {
    let (mut p, tab) = with_storage();
    p.tab_mut(tab).expect("tab").text = "select 1".into();
    p.run_palette(PaletteAction::SaveScript);
    assert!(
        p.scripts
            .as_ref()
            .is_some_and(|d| d.mode == ScriptMode::Save)
    );
    p.run_palette(PaletteAction::OpenScript);
    assert!(
        p.scripts
            .as_ref()
            .is_some_and(|d| d.mode == ScriptMode::Open)
    );
    p.run_palette(PaletteAction::ExportJobs);
    assert!(p.jobs_open);
}
