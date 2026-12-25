//! Appearance and layout preferences: theme and which panels are shown.
//!
//! Stored as plain strings in the key/value settings (no secrets, no schema change). Unknown or
//! missing values fall back to the defaults, so older or hand-edited files never break start-up.

use std::sync::Arc;

use crate::ports::{SettingsRepository, StorageError};

const THEME_KEY: &str = "ui.theme";
const EXPLORER_KEY: &str = "ui.panel.explorer";
const RESULTS_KEY: &str = "ui.panel.results";
const SIDE_PANEL_KEY: &str = "ui.panel.side";
const ALL_DATABASES_KEY: &str = "ui.explorer.all_databases";
const TABLE_ALIASES_KEY: &str = "ui.editor.table_aliases";
const DIAGNOSTICS_KEY: &str = "ui.editor.diagnostics";

/// Which colour scheme to use. `System` follows the operating system.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ThemePreference {
    Light,
    Dark,
    #[default]
    System,
}

impl ThemePreference {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Light => "light",
            Self::Dark => "dark",
            Self::System => "system",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "light" => Some(Self::Light),
            "dark" => Some(Self::Dark),
            "system" => Some(Self::System),
            _ => None,
        }
    }
}

/// The saved layout and appearance. `Default` shows the explorer and the results panel; the
/// History/AI side panel is opt-in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct UiPrefs {
    pub theme: ThemePreference,
    pub explorer: bool,
    pub results: bool,
    pub side_panel: bool,
    /// List system databases and ones the user may not open.
    #[serde(default)]
    pub all_databases: bool,
    /// Completion adds an alias to a table suggested after `FROM` or `JOIN`.
    #[serde(default = "on")]
    pub table_aliases: bool,
    /// Names that do not exist are underlined in the editor.
    #[serde(default = "on")]
    pub diagnostics: bool,
}

fn on() -> bool {
    true
}

impl Default for UiPrefs {
    fn default() -> Self {
        Self {
            theme: ThemePreference::System,
            explorer: true,
            results: true,
            side_panel: false,
            all_databases: false,
            table_aliases: true,
            diagnostics: true,
        }
    }
}

pub struct UiPrefsStore {
    settings: Arc<dyn SettingsRepository>,
}

impl UiPrefsStore {
    pub fn new(settings: Arc<dyn SettingsRepository>) -> Self {
        Self { settings }
    }

    pub async fn load(&self) -> Result<UiPrefs, StorageError> {
        let d = UiPrefs::default();
        let flag = |v: Option<String>, default: bool| match v.as_deref() {
            Some("true") => true,
            Some("false") => false,
            _ => default,
        };
        Ok(UiPrefs {
            theme: self
                .settings
                .get(THEME_KEY)
                .await?
                .as_deref()
                .and_then(ThemePreference::parse)
                .unwrap_or(d.theme),
            explorer: flag(self.settings.get(EXPLORER_KEY).await?, d.explorer),
            results: flag(self.settings.get(RESULTS_KEY).await?, d.results),
            side_panel: flag(self.settings.get(SIDE_PANEL_KEY).await?, d.side_panel),
            all_databases: flag(self.settings.get(ALL_DATABASES_KEY).await?, d.all_databases),
            table_aliases: flag(self.settings.get(TABLE_ALIASES_KEY).await?, d.table_aliases),
            diagnostics: flag(self.settings.get(DIAGNOSTICS_KEY).await?, d.diagnostics),
        })
    }

    pub async fn save(&self, prefs: &UiPrefs) -> Result<(), StorageError> {
        for (key, value) in entries(prefs) {
            self.settings.set(key, value).await?;
        }
        Ok(())
    }

    /// Writes only what differs from `base`, the preferences the front end had before the
    /// change: another program sharing the store keeps what it changed in the others.
    pub async fn save_changes(&self, base: &UiPrefs, prefs: &UiPrefs) -> Result<(), StorageError> {
        for ((key, value), (_, before)) in entries(prefs).into_iter().zip(entries(base)) {
            if value != before {
                self.settings.set(key, value).await?;
            }
        }
        Ok(())
    }
}

fn entries(prefs: &UiPrefs) -> [(&'static str, &'static str); 7] {
    let b = |v: bool| if v { "true" } else { "false" };
    [
        (THEME_KEY, prefs.theme.as_str()),
        (EXPLORER_KEY, b(prefs.explorer)),
        (RESULTS_KEY, b(prefs.results)),
        (SIDE_PANEL_KEY, b(prefs.side_panel)),
        (ALL_DATABASES_KEY, b(prefs.all_databases)),
        (TABLE_ALIASES_KEY, b(prefs.table_aliases)),
        (DIAGNOSTICS_KEY, b(prefs.diagnostics)),
    ]
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::Mutex;

    use async_trait::async_trait;
    use futures::executor::block_on;

    use super::*;

    #[derive(Default)]
    struct MemorySettings(Mutex<HashMap<String, String>>);

    #[async_trait]
    impl SettingsRepository for MemorySettings {
        async fn get(&self, key: &str) -> Result<Option<String>, StorageError> {
            Ok(self.0.lock().unwrap().get(key).cloned())
        }
        async fn set(&self, key: &str, value: &str) -> Result<(), StorageError> {
            self.0.lock().unwrap().insert(key.into(), value.into());
            Ok(())
        }
    }

    #[test]
    fn defaults_when_nothing_is_saved() {
        let store = UiPrefsStore::new(Arc::new(MemorySettings::default()));
        assert_eq!(block_on(store.load()).unwrap(), UiPrefs::default());
    }

    #[test]
    fn saved_preferences_round_trip() {
        let store = UiPrefsStore::new(Arc::new(MemorySettings::default()));
        let prefs = UiPrefs {
            theme: ThemePreference::Dark,
            explorer: false,
            results: false,
            side_panel: true,
            all_databases: true,
            table_aliases: false,
            diagnostics: false,
        };
        block_on(store.save(&prefs)).unwrap();
        assert_eq!(block_on(store.load()).unwrap(), prefs);
    }

    #[test]
    fn saving_a_change_keeps_what_another_program_changed() {
        let settings = Arc::new(MemorySettings::default());
        let store = UiPrefsStore::new(settings.clone());
        let loaded = block_on(store.load()).unwrap();
        // The other program switches the theme; this one, still on the old one, hides a panel.
        let theirs = UiPrefs {
            theme: ThemePreference::Dark,
            ..loaded
        };
        block_on(store.save_changes(&loaded, &theirs)).unwrap();
        let ours = UiPrefs {
            explorer: false,
            ..loaded
        };
        block_on(store.save_changes(&loaded, &ours)).unwrap();
        let stored = block_on(store.load()).unwrap();
        assert_eq!(stored.theme, ThemePreference::Dark);
        assert!(!stored.explorer);
    }

    #[test]
    fn settings_saved_by_an_older_version_get_the_new_ones_on() {
        let settings = Arc::new(MemorySettings::default());
        for (key, value) in [(THEME_KEY, "dark"), (EXPLORER_KEY, "false")] {
            block_on(settings.set(key, value)).unwrap();
        }
        let prefs = block_on(UiPrefsStore::new(settings).load()).unwrap();
        assert!(prefs.table_aliases && prefs.diagnostics && !prefs.explorer);
    }

    #[test]
    fn garbage_values_fall_back_to_defaults() {
        let settings = Arc::new(MemorySettings::default());
        block_on(settings.set(THEME_KEY, "neon")).unwrap();
        block_on(settings.set(EXPLORER_KEY, "maybe")).unwrap();
        let store = UiPrefsStore::new(settings);
        assert_eq!(block_on(store.load()).unwrap(), UiPrefs::default());
    }

    #[test]
    fn theme_names_round_trip() {
        for t in [
            ThemePreference::Light,
            ThemePreference::Dark,
            ThemePreference::System,
        ] {
            assert_eq!(ThemePreference::parse(t.as_str()), Some(t));
        }
    }
}
