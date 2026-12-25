//! Connections declared in `fathom.toml`: there on every start under the same id, read-only in
//! the app, and with passwords that stay in memory. They are never written to the repository or
//! the secret store, and nothing sends their passwords anywhere but to their own server.

use std::collections::HashMap;
use std::sync::Arc;

use async_trait::async_trait;
use domain::{ConnectionId, ConnectionProfile};
use secrecy::SecretString;

use crate::ports::{ConnectionRepository, StorageError};

/// One declared connection. The profile's id must be stable across restarts.
#[derive(Debug)]
pub struct DeclaredConnection {
    pub profile: ConnectionProfile,
    pub password: Option<SecretString>,
}

#[derive(Default)]
pub struct DeclaredConnections {
    items: Vec<ConnectionProfile>,
    passwords: HashMap<ConnectionId, SecretString>,
    problems: Vec<String>,
}

impl DeclaredConnections {
    /// `problems` says what was wrong with entries that are left out.
    pub fn new(connections: Vec<DeclaredConnection>, mut problems: Vec<String>) -> Self {
        let mut items: Vec<ConnectionProfile> = Vec::new();
        let mut passwords = HashMap::new();
        for DeclaredConnection {
            mut profile,
            password,
        } in connections
        {
            if let Some(other) = items.iter().find(|p| p.id == profile.id) {
                problems.push(format!(
                    "`{}` has the same id as `{}` and is left out.",
                    profile.name, other.name
                ));
                continue;
            }
            profile.secret_ref = None;
            profile.set_declared(true);
            if let Some(password) = password {
                passwords.insert(profile.id, password);
            }
            items.push(profile);
        }
        Self {
            items,
            passwords,
            problems,
        }
    }

    pub fn get(&self, id: ConnectionId) -> Option<&ConnectionProfile> {
        self.items.iter().find(|p| p.id == id)
    }

    pub fn password(&self, id: ConnectionId) -> Option<&SecretString> {
        self.passwords.get(&id)
    }

    pub fn problems(&self) -> &[String] {
        &self.problems
    }
}

/// The saved connections with the declared ones beside them.
pub(crate) struct WithDeclared {
    pub declared: Arc<DeclaredConnections>,
    pub saved: Arc<dyn ConnectionRepository>,
}

impl WithDeclared {
    fn refuse(&self, id: ConnectionId) -> Result<(), StorageError> {
        match self.declared.get(id) {
            Some(p) => Err(StorageError::Backend(format!(
                "`{}` is declared in fathom.toml and cannot be changed here",
                p.name
            ))),
            None => Ok(()),
        }
    }
}

#[async_trait]
impl ConnectionRepository for WithDeclared {
    async fn list(&self) -> Result<Vec<ConnectionProfile>, StorageError> {
        let mut all = self.saved.list().await?;
        all.retain(|p| self.declared.get(p.id).is_none());
        all.extend(self.declared.items.iter().cloned());
        Ok(all)
    }

    async fn get(&self, id: ConnectionId) -> Result<ConnectionProfile, StorageError> {
        match self.declared.get(id) {
            Some(p) => Ok(p.clone()),
            None => self.saved.get(id).await,
        }
    }

    async fn save(&self, profile: ConnectionProfile) -> Result<(), StorageError> {
        self.refuse(profile.id)?;
        self.saved.save(profile).await
    }

    async fn delete(&self, id: ConnectionId) -> Result<(), StorageError> {
        self.refuse(id)?;
        self.saved.delete(id).await
    }
}
