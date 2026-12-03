//! Shortcut bindings as egui sees them: the framework-neutral `Keymap` from `client-core`,
//! matched against egui's input.

use client_core::keymap::{Action, Key as NeutralKey, Keymap, Shortcut};
use eframe::egui::{InputState, Key, KeyboardShortcut, Modifiers};

fn to_egui(s: &Shortcut) -> Option<KeyboardShortcut> {
    let key = egui_key(s.key)?;
    let mut modifiers = Modifiers::NONE;
    modifiers.command = s.command;
    modifiers.alt = s.alt;
    modifiers.shift = s.shift;
    Some(KeyboardShortcut::new(modifiers, key))
}

fn egui_key(key: NeutralKey) -> Option<Key> {
    // The neutral names are egui's own `Key::name()` spellings, which `from_name` reads back.
    Key::from_name(key.name())
}

/// Consumes every shortcut pressed this frame and returns the actions they trigger. More specific
/// combinations are tried first, because egui lets `Ctrl+Enter` match a press of
/// `Ctrl+Shift+Enter` too. Actions that act on a bare key are not consumed here (see [`pressed`]).
pub fn poll(keymap: &Keymap, input: &mut InputState) -> Vec<Action> {
    let mut all: Vec<(Action, Shortcut)> = keymap
        .all_bindings()
        .filter(|(a, _)| !a.allows_bare_key())
        .collect();
    all.sort_by_key(|(_, s)| std::cmp::Reverse(s.modifier_count()));
    let mut fired = Vec::new();
    for (action, shortcut) in all {
        if let Some(shortcut) = to_egui(&shortcut)
            && input.consume_shortcut(&shortcut)
            && !fired.contains(&action)
        {
            fired.push(action);
        }
    }
    fired
}

/// Whether a bare-key action was pressed this frame (without consuming the key).
pub fn pressed(keymap: &Keymap, input: &InputState, action: Action) -> bool {
    keymap
        .bindings(action)
        .iter()
        .filter_map(to_egui)
        .any(|s| input.key_pressed(s.logical_key) && input.modifiers.matches_exact(s.modifiers))
}

#[cfg(test)]
mod tests {
    use eframe::egui::{Context, Event, RawInput};

    use super::*;

    #[test]
    fn every_default_binding_maps_to_an_egui_key() {
        let map = Keymap::default();
        for (action, shortcut) in map.all_bindings() {
            assert!(
                to_egui(&shortcut).is_some(),
                "{} -> {}",
                action.id(),
                shortcut.key.name()
            );
        }
    }

    #[test]
    fn the_more_specific_shortcut_wins_when_both_match() {
        let map = Keymap::default();
        let mods = Modifiers::COMMAND | Modifiers::SHIFT;
        let mut input = RawInput::default();
        input.events.push(Event::Key {
            key: Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: mods,
        });
        let mut fired = Vec::new();
        let mut out = Context::default().run_ui(input, |ui| {
            fired = ui.input_mut(|i| poll(&map, i));
        });
        out.textures_delta.clear();
        assert_eq!(fired, vec![Action::ReviewChanges]);
    }
}
