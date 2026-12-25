//! The application menu: the platform's menu bar on macOS, and the same menus in the window
//! elsewhere.

use client_core::keymap::{Action, Keymap};
use gpui_kit::component::{GlobalState, input};
use gpui_kit::{App, KeyBinding, Menu, MenuItem, OsAction};

use crate::keys::binding;

pub mod actions {
    gpui_kit::actions!(
        fathom,
        [
            Quit,
            NewQuery,
            NewConnection,
            ManageInstances,
            SaveQuery,
            SaveQueryAs,
            CancelQuery,
            RunQuery,
            ReviewChanges,
            CommandPalette,
            ToggleExplorer,
            ToggleResults,
            ToggleHistory,
            FocusMode,
            ResetLayout,
            ThemeLight,
            ThemeDark,
            ThemeSystem,
            KeyboardShortcuts,
            Settings,
            AiAssistant,
            ExportResults,
            SaveScript,
            OpenScript,
            StorageConnections,
            BackupDatabases,
            RestoreBackup,
            BackupHistory,
            Jobs,
        ]
    );
}
pub use actions::*;

pub(crate) fn init(cx: &mut App) {
    cx.on_action(|_: &Quit, cx| cx.quit());
    if cfg!(target_os = "macos") {
        cx.bind_keys([KeyBinding::new("cmd-q", Quit, None)]);
    } else {
        cx.bind_keys([KeyBinding::new("ctrl-q", Quit, None)]);
    }
}

/// Shows the configured shortcuts beside the menu items. The keystrokes themselves are taken
/// before they reach a widget (see the workbench), so that they work wherever the keyboard is.
pub(crate) fn bind(keymap: &Keymap, cx: &mut App) {
    let first = |a: Action| keymap.bindings(a).first().map(binding);
    macro_rules! bind {
        ($($action:ident => $menu:ident),*) => {
            $(if let Some(keys) = first(Action::$action) {
                // The bindings live as long as the application.
                cx.bind_keys([KeyBinding::new(keys.leak(), $menu, Some("Fathom"))]);
            })*
        };
    }
    bind!(
        RunQuery => RunQuery,
        ReviewChanges => ReviewChanges,
        SaveQuery => SaveQuery,
        CommandPalette => CommandPalette,
        ToggleExplorer => ToggleExplorer,
        ToggleResults => ToggleResults,
        ToggleSidePanel => ToggleHistory,
        FocusMode => FocusMode,
        ResetLayout => ResetLayout,
        ExportData => ExportResults
    );
}

/// Gives the menus to the platform (macOS shows them in its menu bar) and to the bar drawn in
/// the window elsewhere.
pub(crate) fn install(cx: &mut App) {
    cx.set_menus(menus());
    GlobalState::global_mut(cx).set_app_menus(menus().into_iter().map(Menu::owned).collect());
}

fn menus() -> Vec<Menu> {
    let menu = |name: &'static str, items: Vec<MenuItem>| Menu::new(name).items(items);
    // macOS puts Quit under the application's own menu; elsewhere it closes the File menu.
    let mac = cfg!(target_os = "macos");
    let quit = || MenuItem::action("Quit Fathom", Quit);
    let mut menus = vec![
        menu(
            "File",
            vec![
                MenuItem::action("New query", NewQuery),
                MenuItem::separator(),
                MenuItem::action("Add database instance...", NewConnection),
                MenuItem::action("Database instances...", ManageInstances),
                MenuItem::separator(),
                MenuItem::action("Save query", SaveQuery),
                MenuItem::action("Save query as...", SaveQueryAs),
                MenuItem::separator(),
                MenuItem::action("Save to storage...", SaveScript),
                MenuItem::action("Open from storage...", OpenScript),
                MenuItem::action("Export results...", ExportResults),
                MenuItem::action("Storage connections...", StorageConnections),
                MenuItem::separator(),
                MenuItem::action("Settings...", Settings),
            ]
            .into_iter()
            .chain(
                (!mac)
                    .then(|| [MenuItem::separator(), quit()])
                    .into_iter()
                    .flatten(),
            )
            .collect(),
        ),
        menu(
            "Edit",
            vec![
                MenuItem::os_action("Undo", input::Undo, OsAction::Undo),
                MenuItem::os_action("Redo", input::Redo, OsAction::Redo),
                MenuItem::separator(),
                MenuItem::os_action("Cut", input::Cut, OsAction::Cut),
                MenuItem::os_action("Copy", input::Copy, OsAction::Copy),
                MenuItem::os_action("Paste", input::Paste, OsAction::Paste),
                MenuItem::os_action("Select all", input::SelectAll, OsAction::SelectAll),
            ],
        ),
        menu(
            "Query",
            vec![
                MenuItem::action("Run query", RunQuery),
                MenuItem::action("Cancel query", CancelQuery),
                MenuItem::action("Review and apply row changes", ReviewChanges),
            ],
        ),
        menu(
            "Backup",
            vec![
                MenuItem::action("Back up databases...", BackupDatabases),
                MenuItem::action("Restore a backup...", RestoreBackup),
                MenuItem::action("Backup history", BackupHistory),
                MenuItem::separator(),
                MenuItem::action("Jobs", Jobs),
            ],
        ),
        menu(
            "View",
            vec![
                MenuItem::action("Command palette", CommandPalette),
                MenuItem::separator(),
                MenuItem::action("Explorer", ToggleExplorer),
                MenuItem::action("Results panel", ToggleResults),
                MenuItem::action("Query history", ToggleHistory),
                MenuItem::action("AI assistant", AiAssistant),
                MenuItem::action("Focus mode", FocusMode),
                MenuItem::action("Reset layout", ResetLayout),
                MenuItem::separator(),
                MenuItem::action("Theme: light", ThemeLight),
                MenuItem::action("Theme: dark", ThemeDark),
                MenuItem::action("Theme: follow the system", ThemeSystem),
            ],
        ),
        menu(
            "Help",
            vec![MenuItem::action("Keyboard shortcuts", KeyboardShortcuts)],
        ),
    ];
    if mac {
        menus.insert(0, menu("Fathom", vec![quit()]));
    }
    menus
}
