//! The editor tabs of each connection, so they come back when it is opened again.
//!
//! Stored as JSON per connection in the key/value settings (like the query history, this is the
//! user's own SQL on their own machine). Unreadable content counts as "no tabs".

use std::sync::Arc;

use domain::{ConnectionId, SavedQueryId};
use serde::{Deserialize, Serialize};

use crate::ports::{SettingsRepository, StorageError};

const PREFIX: &str = "ui.tabs.";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedTab {
    pub title: String,
    pub text: String,
    /// The database of the server the tab was in.
    #[serde(default)]
    pub database: Option<String>,
    /// The saved query it shows.
    #[serde(default)]
    pub saved: Option<SavedQueryId>,
}

fn key(connection: ConnectionId) -> String {
    format!("{PREFIX}{}", connection.0)
}

pub struct TabsStore {
    settings: Arc<dyn SettingsRepository>,
}

impl TabsStore {
    pub fn new(settings: Arc<dyn SettingsRepository>) -> Self {
        Self { settings }
    }

    pub async fn load(&self, connection: ConnectionId) -> Result<Vec<SavedTab>, StorageError> {
        Ok(self
            .settings
            .get(&key(connection))
            .await?
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default())
    }

    pub async fn save(
        &self,
        connection: ConnectionId,
        tabs: &[SavedTab],
    ) -> Result<(), StorageError> {
        let text = serde_json::to_string(tabs).map_err(|e| StorageError::Backend(e.to_string()))?;
        self.settings.set(&key(connection), &text).await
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
    fn tabs_round_trip_per_connection() {
        let store = TabsStore::new(Arc::new(Memory::default()));
        let (a, b) = (ConnectionId::new(), ConnectionId::new());
        let tabs = vec![
            SavedTab {
                title: "one".into(),
                text: "select 1;\nselect 'é'".into(),
                database: Some("shop".into()),
                saved: Some(SavedQueryId::new()),
            },
            SavedTab {
                title: "two".into(),
                text: "x".into(),
                database: None,
                saved: None,
            },
        ];
        assert_eq!(block_on(store.load(a)), Ok(vec![]));
        block_on(store.save(a, &tabs)).expect("save");
        assert_eq!(block_on(store.load(a)), Ok(tabs));
        assert_eq!(block_on(store.load(b)), Ok(vec![]));
    }

    #[test]
    fn unreadable_content_counts_as_no_tabs() {
        let settings = Arc::new(Memory::default());
        let store = TabsStore::new(settings.clone());
        let id = ConnectionId::new();
        block_on(settings.set(&key(id), "not json")).expect("set");
        assert_eq!(block_on(store.load(id)), Ok(vec![]));
    }
}
