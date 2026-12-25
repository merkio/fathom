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

    /// Saves a front end's tabs without dropping what another one (a second program, or
    /// another browser tab) saved meanwhile. `base` is what this front end last loaded or
    /// saved: see [`merge`].
    pub async fn save_merged(
        &self,
        connection: ConnectionId,
        base: &[SavedTab],
        tabs: &[SavedTab],
    ) -> Result<(), StorageError> {
        // Serialising `SavedTab`s cannot fail.
        let change = |stored: Option<String>| {
            let theirs: Vec<SavedTab> = stored
                .and_then(|text| serde_json::from_str(&text).ok())
                .unwrap_or_default();
            serde_json::to_string(&merge(base, tabs, &theirs)).unwrap_or_else(|_| "[]".into())
        };
        self.settings.update(&key(connection), &change).await
    }
}

/// A three-way merge: `ours`, less what someone else removed or changed since `base`, plus what
/// they added or changed. A tab both sides changed is kept twice, so no SQL is lost.
pub fn merge(base: &[SavedTab], ours: &[SavedTab], theirs: &[SavedTab]) -> Vec<SavedTab> {
    // Removes one equal entry, so that equal tabs are counted, not just seen.
    fn take(list: &mut Vec<&SavedTab>, tab: &SavedTab) -> bool {
        let at = list.iter().position(|t| *t == tab);
        at.map(|at| list.remove(at)).is_some()
    }
    let mut removed: Vec<&SavedTab> = base.iter().collect();
    let mut added: Vec<&SavedTab> = theirs.iter().filter(|t| !take(&mut removed, t)).collect();
    let mut merged: Vec<SavedTab> = ours
        .iter()
        .filter(|t| !take(&mut removed, t))
        .cloned()
        .collect();
    for tab in ours {
        take(&mut added, tab);
    }
    merged.extend(added.into_iter().cloned());
    merged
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

    fn tab(title: &str, text: &str) -> SavedTab {
        SavedTab {
            title: title.into(),
            text: text.into(),
            database: None,
            saved: None,
        }
    }

    #[test]
    fn two_front_ends_on_one_connection_lose_nothing() {
        let store = TabsStore::new(Arc::new(Memory::default()));
        let id = ConnectionId::new();
        let start = vec![tab("one", "select 1")];
        block_on(store.save(id, &start)).expect("save");
        // Both loaded `start`. The first adds a tab, the second edits the old one.
        let first = vec![start[0].clone(), tab("two", "select 2")];
        block_on(store.save_merged(id, &start, &first)).expect("save");
        let second = vec![tab("one", "select 1 + 1")];
        block_on(store.save_merged(id, &start, &second)).expect("save");
        assert_eq!(
            block_on(store.load(id)),
            Ok(vec![second[0].clone(), first[1].clone()])
        );
        // The first saves again: its added tab is not doubled, the edit survives, and its
        // untouched copy of `one` does not come back.
        let again = vec![first[0].clone(), tab("two", "select 22")];
        block_on(store.save_merged(id, &first, &again)).expect("save");
        assert_eq!(
            block_on(store.load(id)),
            Ok(vec![again[1].clone(), second[0].clone()])
        );
    }

    #[test]
    fn a_front_end_alone_saves_exactly_what_it_has() {
        let a = vec![tab("a", "1"), tab("a", "1"), tab("b", "2")];
        let b = vec![tab("b", "2"), tab("a", "1")];
        assert_eq!(merge(&a, &b, &a), b);
        assert_eq!(merge(&a, &[], &a), Vec::new());
    }

    #[test]
    fn a_tab_both_changed_is_kept_twice() {
        let base = vec![tab("q", "old")];
        let merged = merge(&base, &[tab("q", "mine")], &[tab("q", "theirs")]);
        assert_eq!(merged, vec![tab("q", "mine"), tab("q", "theirs")]);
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
