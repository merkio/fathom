//! The application menu: the platform's menu bar on macOS, and the same menus in the window
//! elsewhere.

use client_core::keymap::{Action, Keymap};
use gpui_kit::component::input;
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
        ResetLayout => ResetLayout
    );
}

pub(crate) fn install(cx: &mut App) {
    cx.set_menus(menus());
}

fn menus() -> Vec<Menu> {
    let menu = |name: &'static str, items: Vec<MenuItem>| Menu::new(name).items(items);
    vec![
        menu("Fathom", vec![MenuItem::action("Quit Fathom", Quit)]),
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
            ],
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
            "View",
            vec![
                MenuItem::action("Command palette", CommandPalette),
                MenuItem::separator(),
                MenuItem::action("Explorer", ToggleExplorer),
                MenuItem::action("Results panel", ToggleResults),
                MenuItem::action("Query history", ToggleHistory),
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
    ]
}
