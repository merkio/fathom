//! Keyboard shortcuts: every action has a default binding that `[keys]` in `fathom.toml` can
//! replace, add to or remove.
//!
//! The file maps an action id to one combination or a list of them:
//!
//! ```toml
//! [keys]
//! run_query = "Ctrl+Enter"
//! save_query = ["Ctrl+S", "F2"]
//! export_data = "none"
//! ```
//!
//! `Ctrl` (also `Cmd`, `Command`, `Mod`) is the platform's command key: Control on Windows and
//! Linux, Command on macOS. `Alt` (`Option`) and `Shift` are what they say.

use std::collections::{BTreeMap, BTreeSet};

/// A key, named the way the `[keys]` table spells it. Which keys exist is deliberately small and
/// framework-neutral; each UI frontend maps these names to its own key type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Key(&'static str);

/// Canonical name, then accepted spellings (compared case-insensitively).
const KEYS: &[(&str, &[&str])] = &[
    ("Enter", &["return"]),
    ("Space", &[" "]),
    ("Escape", &["esc"]),
    ("Tab", &[]),
    ("Backspace", &[]),
    ("Delete", &["del"]),
    ("Insert", &["ins"]),
    ("Home", &[]),
    ("End", &[]),
    ("PageUp", &["pgup"]),
    ("PageDown", &["pgdn"]),
    ("Up", &["arrowup"]),
    ("Down", &["arrowdown"]),
    ("Left", &["arrowleft"]),
    ("Right", &["arrowright"]),
    ("Comma", &[","]),
    ("Period", &["."]),
    ("Minus", &["-"]),
    ("Plus", &["+"]),
    ("Equals", &["="]),
    ("Slash", &["/"]),
    ("Backslash", &["\\"]),
    ("Semicolon", &[";"]),
    ("OpenBracket", &["["]),
    ("CloseBracket", &["]"]),
    ("Backtick", &["`"]),
    ("A", &[]),
    ("B", &[]),
    ("C", &[]),
    ("D", &[]),
    ("E", &[]),
    ("F", &[]),
    ("G", &[]),
    ("H", &[]),
    ("I", &[]),
    ("J", &[]),
    ("K", &[]),
    ("L", &[]),
    ("M", &[]),
    ("N", &[]),
    ("O", &[]),
    ("P", &[]),
    ("Q", &[]),
    ("R", &[]),
    ("S", &[]),
    ("T", &[]),
    ("U", &[]),
    ("V", &[]),
    ("W", &[]),
    ("X", &[]),
    ("Y", &[]),
    ("Z", &[]),
    ("0", &["num0"]),
    ("1", &["num1"]),
    ("2", &["num2"]),
    ("3", &["num3"]),
    ("4", &["num4"]),
    ("5", &["num5"]),
    ("6", &["num6"]),
    ("7", &["num7"]),
    ("8", &["num8"]),
    ("9", &["num9"]),
    ("F1", &[]),
    ("F2", &[]),
    ("F3", &[]),
    ("F4", &[]),
    ("F5", &[]),
    ("F6", &[]),
    ("F7", &[]),
    ("F8", &[]),
    ("F9", &[]),
    ("F10", &[]),
    ("F11", &[]),
    ("F12", &[]),
];

impl Key {
    pub const ENTER: Key = Key("Enter");
    pub const SPACE: Key = Key("Space");
    pub const DELETE: Key = Key("Delete");
    pub const BACKSPACE: Key = Key("Backspace");
    pub const E: Key = Key("E");
    pub const F: Key = Key("F");
    pub const H: Key = Key("H");
    pub const I: Key = Key("I");
    pub const K: Key = Key("K");
    pub const L: Key = Key("L");
    pub const S: Key = Key("S");
    pub const NUM1: Key = Key("1");
    pub const NUM2: Key = Key("2");

    /// The canonical name: what is shown, and what frontends map from.
    pub fn name(self) -> &'static str {
        self.0
    }

    /// Reads a key name, ignoring case and accepting the common aliases.
    pub fn parse(text: &str) -> Option<Key> {
        KEYS.iter()
            .find(|(name, aliases)| {
                name.eq_ignore_ascii_case(text)
                    || aliases.iter().any(|a| a.eq_ignore_ascii_case(text))
            })
            .map(|(name, _)| Key(name))
    }

    fn is_function_key(self) -> bool {
        self.0.len() >= 2
            && self.0.starts_with('F')
            && self.0[1..].bytes().all(|b| b.is_ascii_digit())
    }
}

/// A key with modifiers. `command` is the platform's command key: Control on Windows and Linux,
/// Command on macOS.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Shortcut {
    pub command: bool,
    pub alt: bool,
    pub shift: bool,
    pub key: Key,
}

impl Shortcut {
    pub const fn bare(key: Key) -> Self {
        Self {
            command: false,
            alt: false,
            shift: false,
            key,
        }
    }

    pub const fn command(key: Key) -> Self {
        Self {
            command: true,
            ..Self::bare(key)
        }
    }

    pub const fn command_shift(key: Key) -> Self {
        Self {
            command: true,
            shift: true,
            ..Self::bare(key)
        }
    }

    /// How many modifiers it needs; the more, the more specific.
    pub fn modifier_count(&self) -> u8 {
        u8::from(self.command) + u8::from(self.alt) + u8::from(self.shift)
    }

    fn has_modifier_or_function_key(&self) -> bool {
        self.modifier_count() > 0 || self.key.is_function_key()
    }
}

/// Everything the keyboard can trigger. The id is the name used in `fathom.toml`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Action {
    RunQuery,
    ReviewChanges,
    SaveQuery,
    CommandPalette,
    ExportData,
    FocusMode,
    ToggleExplorer,
    ToggleResults,
    ToggleSidePanel,
    ResetLayout,
    AskAi,
    Autocomplete,
    StageDeletion,
}

impl Action {
    pub const ALL: [Action; 13] = [
        Action::RunQuery,
        Action::ReviewChanges,
        Action::SaveQuery,
        Action::CommandPalette,
        Action::ExportData,
        Action::FocusMode,
        Action::ToggleExplorer,
        Action::ToggleResults,
        Action::ToggleSidePanel,
        Action::ResetLayout,
        Action::AskAi,
        Action::Autocomplete,
        Action::StageDeletion,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Action::RunQuery => "run_query",
            Action::ReviewChanges => "review_changes",
            Action::SaveQuery => "save_query",
            Action::CommandPalette => "command_palette",
            Action::ExportData => "export_data",
            Action::FocusMode => "focus_mode",
            Action::ToggleExplorer => "toggle_explorer",
            Action::ToggleResults => "toggle_results",
            Action::ToggleSidePanel => "toggle_side_panel",
            Action::ResetLayout => "reset_layout",
            Action::AskAi => "ask_ai",
            Action::Autocomplete => "autocomplete",
            Action::StageDeletion => "stage_deletion",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Action::RunQuery => "Run query",
            Action::ReviewChanges => "Review and apply row changes",
            Action::SaveQuery => "Save query",
            Action::CommandPalette => "Command palette",
            Action::ExportData => "Export results",
            Action::FocusMode => "Focus mode",
            Action::ToggleExplorer => "Show or hide the explorer",
            Action::ToggleResults => "Show or hide the results panel",
            Action::ToggleSidePanel => "Show or hide the history and AI panel",
            Action::ResetLayout => "Reset the layout",
            Action::AskAi => "Ask the AI (focus the prompt)",
            Action::Autocomplete => "Show autocomplete",
            Action::StageDeletion => "Mark the ticked rows for deletion",
        }
    }

    /// Bare keys are fine here: they only act where no text is being typed.
    pub fn allows_bare_key(self) -> bool {
        self == Action::StageDeletion
    }

    fn from_id(id: &str) -> Option<Action> {
        Action::ALL.into_iter().find(|a| a.id() == id)
    }

    fn defaults(self) -> Vec<Shortcut> {
        let cmd = Shortcut::command;
        let cmd_shift = Shortcut::command_shift;
        match self {
            Action::RunQuery => vec![cmd(Key::ENTER)],
            Action::ReviewChanges => vec![cmd_shift(Key::ENTER)],
            Action::SaveQuery => vec![cmd(Key::S)],
            Action::CommandPalette => vec![cmd(Key::K)],
            Action::ExportData => vec![cmd_shift(Key::E)],
            Action::FocusMode => vec![cmd_shift(Key::F)],
            Action::ToggleExplorer => vec![cmd(Key::NUM1)],
            Action::ToggleResults => vec![cmd(Key::NUM2)],
            Action::ToggleSidePanel => vec![cmd(Key::H)],
            Action::ResetLayout => vec![cmd_shift(Key::L)],
            Action::AskAi => vec![cmd(Key::I)],
            Action::Autocomplete => vec![cmd(Key::SPACE)],
            Action::StageDeletion => {
                vec![Shortcut::bare(Key::DELETE), Shortcut::bare(Key::BACKSPACE)]
            }
        }
    }
}

/// The bindings in force, plus anything wrong with the user's `[keys]` table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Keymap {
    bindings: BTreeMap<Action, Vec<Shortcut>>,
    /// The actions whose bindings the user's `[keys]` replaced.
    overridden: BTreeSet<Action>,
    problems: Vec<String>,
}

impl Default for Keymap {
    fn default() -> Self {
        Self {
            bindings: Action::ALL.into_iter().map(|a| (a, a.defaults())).collect(),
            overridden: BTreeSet::new(),
            problems: Vec::new(),
        }
    }
}

/// Parses `"Ctrl+Shift+E"`, `"F2"`, `"Alt+Enter"`.
pub fn parse_shortcut(text: &str) -> Result<Shortcut, String> {
    let mut shortcut = Shortcut::bare(Key::ENTER);
    let mut key: Option<Key> = None;
    for part in text.split('+').map(str::trim) {
        // A trailing "+" (as in "Ctrl++") splits into empty parts: that is the Plus key.
        let part = if part.is_empty() { "+" } else { part };
        match part.to_lowercase().as_str() {
            "ctrl" | "control" | "cmd" | "command" | "mod" => shortcut.command = true,
            "alt" | "option" | "opt" => shortcut.alt = true,
            "shift" => shortcut.shift = true,
            _ => {
                if key.is_some() {
                    return Err(format!("`{text}` has more than one key"));
                }
                key = Some(Key::parse(part).ok_or_else(|| format!("unknown key `{part}`"))?);
            }
        }
    }
    shortcut.key = key.ok_or_else(|| format!("`{text}` has no key"))?;
    Ok(shortcut)
}

impl Keymap {
    /// The defaults with the user's `[keys]` applied. Mistakes are collected in
    /// [`Keymap::problems`] and the affected action keeps its default.
    pub fn with_overrides(overrides: &BTreeMap<String, Vec<String>>) -> Self {
        let mut map = Self::default();
        for (id, combos) in overrides {
            let Some(action) = Action::from_id(id) else {
                map.problems.push(format!(
                    "keys.{id}: no such action. Known: {}.",
                    Action::ALL.map(Action::id).join(", ")
                ));
                continue;
            };
            let mut parsed = Vec::new();
            let mut ok = true;
            for text in combos {
                if text.eq_ignore_ascii_case("none") {
                    continue;
                }
                match parse_shortcut(text) {
                    Ok(s) if !action.allows_bare_key() && !s.has_modifier_or_function_key() => {
                        map.problems.push(format!(
                            "keys.{id}: `{text}` needs Ctrl, Alt or Cmd (a bare key would stop you typing)."
                        ));
                        ok = false;
                    }
                    Ok(s) => parsed.push(s),
                    Err(e) => {
                        map.problems.push(format!("keys.{id}: {e}."));
                        ok = false;
                    }
                }
            }
            if ok {
                map.bindings.insert(action, parsed);
                map.overridden.insert(action);
            }
        }
        map.report_conflicts();
        map
    }

    fn report_conflicts(&mut self) {
        let mut seen: BTreeMap<String, Action> = BTreeMap::new();
        for action in Action::ALL {
            for s in self.bindings.get(&action).into_iter().flatten() {
                let name = format_shortcut(s);
                if let Some(other) = seen.insert(name.clone(), action)
                    && other != action
                {
                    self.problems.push(format!(
                        "{name} is bound to both `{}` and `{}`; only one of them will fire.",
                        other.id(),
                        action.id()
                    ));
                }
            }
        }
    }

    /// Every binding with its action, in action order.
    pub fn all_bindings(&self) -> impl Iterator<Item = (Action, Shortcut)> + '_ {
        self.bindings
            .iter()
            .flat_map(|(a, list)| list.iter().map(|s| (*a, *s)))
    }

    /// What the user's `[keys]` replaced: for a front end that has defaults of its own (a
    /// browser keeps some combinations for itself).
    pub fn overrides(&self) -> impl Iterator<Item = (Action, &[Shortcut])> {
        self.overridden.iter().map(|a| (*a, self.bindings(*a)))
    }

    pub fn problems(&self) -> &[String] {
        &self.problems
    }

    pub fn bindings(&self, action: Action) -> &[Shortcut] {
        self.bindings.get(&action).map_or(&[], Vec::as_slice)
    }

    /// The default bindings, for the shortcuts list.
    pub fn defaults(action: Action) -> Vec<Shortcut> {
        action.defaults()
    }

    /// The first binding as text ("Ctrl+Shift+E"), for hints and menus.
    pub fn hint(&self, action: Action) -> Option<String> {
        self.bindings(action).first().map(format_shortcut)
    }
}

/// The shortcut as text: "Ctrl+Shift+E" (on macOS "Shift+Cmd+E").
pub fn format_shortcut(s: &Shortcut) -> String {
    let mut parts: Vec<&str> = Vec::new();
    if cfg!(target_os = "macos") {
        if s.shift {
            parts.push("Shift");
        }
        if s.alt {
            parts.push("Option");
        }
        if s.command {
            parts.push("Cmd");
        }
    } else {
        if s.command {
            parts.push("Ctrl");
        }
        if s.alt {
            parts.push("Alt");
        }
        if s.shift {
            parts.push("Shift");
        }
    }
    parts.push(s.key.name());
    parts.join("+")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn overrides(pairs: &[(&str, &[&str])]) -> BTreeMap<String, Vec<String>> {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), v.iter().map(|s| (*s).to_owned()).collect()))
            .collect()
    }

    #[test]
    fn parses_combinations_case_insensitively() {
        let s = parse_shortcut("ctrl+shift+e").expect("valid");
        assert_eq!(s, Shortcut::command_shift(Key::E));
        assert_eq!(parse_shortcut("F2").expect("valid").key.name(), "F2");
        assert_eq!(parse_shortcut("Alt+enter").expect("valid").key, Key::ENTER);
        assert_eq!(parse_shortcut("Ctrl+1").expect("valid").key, Key::NUM1);
        assert!(parse_shortcut("Ctrl+Shift").is_err());
        assert!(parse_shortcut("Ctrl+Nope").is_err());
        assert!(parse_shortcut("Ctrl+A+B").is_err());
    }

    #[test]
    fn every_action_has_a_unique_id_and_a_default() {
        let mut ids: Vec<_> = Action::ALL.iter().map(|a| a.id()).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), Action::ALL.len());
        let map = Keymap::default();
        for a in Action::ALL {
            assert!(!map.bindings(a).is_empty(), "{} has no default", a.id());
        }
        assert!(map.problems().is_empty(), "{:?}", map.problems());
    }

    #[test]
    fn overrides_replace_add_and_remove_bindings() {
        let map = Keymap::with_overrides(&overrides(&[
            ("run_query", &["Ctrl+R"]),
            ("save_query", &["Ctrl+S", "F2"]),
            ("export_data", &["none"]),
        ]));
        assert!(map.problems().is_empty(), "{:?}", map.problems());
        assert_eq!(map.hint(Action::RunQuery).as_deref(), Some("Ctrl+R"));
        assert_eq!(map.bindings(Action::SaveQuery).len(), 2);
        assert!(map.bindings(Action::ExportData).is_empty());
        assert_eq!(map.hint(Action::ExportData), None);
        // Untouched actions keep their defaults.
        assert_eq!(
            map.bindings(Action::CommandPalette),
            Keymap::defaults(Action::CommandPalette)
        );
    }

    #[test]
    fn mistakes_are_reported_and_the_default_stays() {
        let map = Keymap::with_overrides(&overrides(&[
            ("run_querry", &["Ctrl+R"]),
            ("save_query", &["Ctrl+Banana"]),
            ("focus_mode", &["X"]),
            ("export_data", &["Ctrl+S"]),
        ]));
        let text = map.problems().join("\n");
        assert!(text.contains("no such action"), "{text}");
        assert!(text.contains("unknown key"), "{text}");
        assert!(text.contains("needs Ctrl"), "{text}");
        assert!(text.contains("bound to both"), "{text}");
        assert_eq!(
            map.bindings(Action::SaveQuery),
            Keymap::defaults(Action::SaveQuery)
        );
        assert_eq!(
            map.bindings(Action::FocusMode),
            Keymap::defaults(Action::FocusMode)
        );
    }

    #[test]
    fn only_what_the_file_replaced_counts_as_overridden() {
        let map = Keymap::with_overrides(&overrides(&[
            ("run_query", &["Ctrl+R"]),
            ("export_data", &["none"]),
            ("save_query", &["Ctrl+Banana"]),
        ]));
        let replaced: Vec<_> = map.overrides().map(|(a, s)| (a.id(), s.len())).collect();
        assert_eq!(replaced, [("run_query", 1), ("export_data", 0)]);
        assert_eq!(Keymap::default().overrides().count(), 0);
    }

    #[test]
    fn only_deletion_may_use_a_bare_key() {
        let map = Keymap::with_overrides(&overrides(&[("stage_deletion", &["Delete"])]));
        assert!(map.problems().is_empty(), "{:?}", map.problems());
        let map = Keymap::with_overrides(&overrides(&[("run_query", &["F5"])]));
        assert!(map.problems().is_empty(), "function keys need no modifier");
    }
}
