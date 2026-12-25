//! The configured shortcuts (`client-core`'s `Keymap`) as GPUI keystrokes.

use client_core::keymap::{Action, Keymap, Shortcut};
use gpui_kit::Keystroke;

/// GPUI's name for the platform's command key.
const COMMAND: &str = if cfg!(target_os = "macos") {
    "cmd"
} else {
    "ctrl"
};

/// GPUI's name for a key.
fn key_name(s: &Shortcut) -> String {
    match s.key.name() {
        "Comma" => ",".into(),
        "Period" => ".".into(),
        "Minus" => "-".into(),
        "Plus" => "+".into(),
        "Equals" => "=".into(),
        "Slash" => "/".into(),
        "Backslash" => "\\".into(),
        "Semicolon" => ";".into(),
        "OpenBracket" => "[".into(),
        "CloseBracket" => "]".into(),
        "Backtick" => "`".into(),
        other => other.to_lowercase(),
    }
}

/// The binding as `cx.bind_keys` writes it.
pub fn binding(s: &Shortcut) -> String {
    let mut parts = Vec::new();
    if s.command {
        parts.push(COMMAND.to_owned());
    }
    if s.alt {
        parts.push("alt".to_owned());
    }
    if s.shift {
        parts.push("shift".to_owned());
    }
    parts.push(key_name(s));
    parts.join("-")
}

/// The platform's command key: Control, or Command on macOS.
pub fn command(m: &gpui_kit::Modifiers) -> bool {
    if cfg!(target_os = "macos") {
        m.platform
    } else {
        m.control
    }
}

/// Whether a keystroke is exactly this shortcut.
pub fn matches(s: &Shortcut, k: &Keystroke) -> bool {
    let m = &k.modifiers;
    let other_command = if cfg!(target_os = "macos") {
        m.control
    } else {
        m.platform
    };
    k.key.eq_ignore_ascii_case(&key_name(s))
        && command(m) == s.command
        && m.alt == s.alt
        && m.shift == s.shift
        && !other_command
}

/// The action a keystroke is bound to, among those `wanted` picks.
pub fn action_for(
    keymap: &Keymap,
    k: &Keystroke,
    wanted: impl Fn(Action) -> bool,
) -> Option<Action> {
    keymap
        .all_bindings()
        .find(|(a, s)| wanted(*a) && matches(s, k))
        .map(|(a, _)| a)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_default_binding_is_a_keystroke_gpui_reads() {
        for (action, s) in Keymap::default().all_bindings() {
            let text = binding(&s);
            let parsed = Keystroke::parse(text.clone().leak()).ok();
            assert!(
                parsed.is_some_and(|k| matches(&s, &k)),
                "{}: {text}",
                action.id()
            );
        }
    }

    #[test]
    fn modifiers_must_match_exactly() {
        let map = Keymap::default();
        let press = |text: &'static str| {
            let k = Keystroke::parse(text).ok()?;
            action_for(&map, &k, |_| true)
        };
        let cmd = |rest: &str| format!("{COMMAND}-{rest}").leak();
        assert_eq!(press(cmd("enter")), Some(Action::RunQuery));
        assert_eq!(press(cmd("shift-enter")), Some(Action::ReviewChanges));
        assert_eq!(press("enter"), None);
        assert_eq!(press(cmd("alt-enter")), None);
    }
}
