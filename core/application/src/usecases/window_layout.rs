//! Where a desktop window was and how its panels were sized, so both are back the next time.
//! One JSON value in the key/value settings; unreadable content counts as "nothing saved".

use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::ports::{SettingsRepository, StorageError};

/// Sizes in logical pixels. `None` leaves the front end's default.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WindowLayout {
    pub x: Option<f32>,
    pub y: Option<f32>,
    pub width: Option<f32>,
    pub height: Option<f32>,
    pub maximized: bool,
    pub explorer_width: Option<f32>,
    pub side_panel_width: Option<f32>,
    pub results_height: Option<f32>,
}

pub struct WindowLayoutStore {
    settings: Arc<dyn SettingsRepository>,
    key: &'static str,
}

impl WindowLayoutStore {
    /// `key` names the front end: each keeps its own window.
    pub fn new(settings: Arc<dyn SettingsRepository>, key: &'static str) -> Self {
        Self { settings, key }
    }

    pub async fn load(&self) -> Result<WindowLayout, StorageError> {
        Ok(self
            .settings
            .get(self.key)
            .await?
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default())
    }

    pub async fn save(&self, layout: &WindowLayout) -> Result<(), StorageError> {
        let text =
            serde_json::to_string(layout).map_err(|e| StorageError::Backend(e.to_string()))?;
        self.settings.set(self.key, &text).await
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::Mutex;

    use async_trait::async_trait;
    use futures::executor::block_on;

    use super::*;

    #[derive(Default)]
    struct Memory(Mutex<HashMap<String, String>>);

    #[async_trait]
    impl SettingsRepository for Memory {
        async fn get(&self, key: &str) -> Result<Option<String>, StorageError> {
            Ok(self.0.lock().expect("lock").get(key).cloned())
        }
        async fn set(&self, key: &str, value: &str) -> Result<(), StorageError> {
            self.0
                .lock()
                .expect("lock")
                .insert(key.into(), value.into());
            Ok(())
        }
    }

    #[test]
    fn layouts_round_trip_and_bad_or_partial_content_is_harmless() {
        let settings = Arc::new(Memory::default());
        let store = WindowLayoutStore::new(settings.clone(), "ui.test.window");
        assert_eq!(block_on(store.load()), Ok(WindowLayout::default()));
        let layout = WindowLayout {
            x: Some(10.0),
            width: Some(1200.0),
            maximized: true,
            results_height: Some(300.0),
            ..WindowLayout::default()
        };
        block_on(store.save(&layout)).expect("save");
        assert_eq!(block_on(store.load()), Ok(layout));
        for (stored, width) in [("nonsense", None), (r#"{"width":5.0,"new":1}"#, Some(5.0))] {
            block_on(settings.set("ui.test.window", stored)).expect("set");
            assert_eq!(block_on(store.load()).expect("load").width, width);
        }
    }
}
