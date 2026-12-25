//! Connection management: CRUD, test and session lifecycle.
//!
//! Passwords go to the `SecretStore` only. Profiles carry a `SecretRef`, never the secret.

use std::sync::Arc;

use domain::{ConnectionId, ConnectionProfile, DatabaseModel, SecretRef};
use secrecy::SecretString;

use crate::error::UseCaseError;
use crate::gate::{Gate, own_secret};
use crate::ports::{ConnectionRepository, DbSession, SecretStore, StorageError};
use crate::registry::DriverRegistry;

/// What a front end sent, without what only the backend may say.
fn from_front_end(
    mut profile: ConnectionProfile,
    gate: &Gate,
) -> Result<ConnectionProfile, UseCaseError> {
    profile.set_declared(false);
    profile.secret_ref = own_secret(&profile);
    gate.policy
        .front_end_profile(&profile)
        .map_err(UseCaseError::Blocked)?;
    Ok(profile)
}

fn refuse_declared(gate: &Gate, id: ConnectionId) -> Result<(), UseCaseError> {
    match gate.declared.get(id) {
        Some(p) => Err(UseCaseError::Blocked(format!(
            "`{}` is declared in fathom.toml and cannot be changed here.",
            p.name
        ))),
        None => Ok(()),
    }
}

pub struct SaveConnection {
    repo: Arc<dyn ConnectionRepository>,
    secrets: Arc<dyn SecretStore>,
    gate: Gate,
}

impl SaveConnection {
    pub fn new(repo: Arc<dyn ConnectionRepository>, secrets: Arc<dyn SecretStore>) -> Self {
        let gate = Gate::open(secrets.clone());
        Self {
            repo,
            secrets,
            gate,
        }
    }

    pub(crate) fn with_gate(mut self, gate: Gate) -> Self {
        self.gate = gate;
        self
    }

    /// Validates and stores the profile. A `Some` password is written to the secret store and
    /// the profile gets its `secret_ref`; `None` leaves any existing secret untouched.
    pub async fn execute(
        &self,
        profile: ConnectionProfile,
        password: Option<SecretString>,
    ) -> Result<ConnectionProfile, UseCaseError> {
        refuse_declared(&self.gate, profile.id)?;
        let mut profile = from_front_end(profile, &self.gate)?;
        profile.validate()?;
        if let Some(password) = password {
            let key = SecretRef::for_connection(profile.id);
            self.secrets.set(&key, password).await?;
            profile.secret_ref = Some(key);
        }
        self.repo.save(profile.clone()).await?;
        Ok(profile)
    }
}

pub struct ListConnections {
    repo: Arc<dyn ConnectionRepository>,
}

impl ListConnections {
    pub fn new(repo: Arc<dyn ConnectionRepository>) -> Self {
        Self { repo }
    }

    /// Profiles sorted by name (case-insensitive) for stable display.
    pub async fn execute(&self) -> Result<Vec<ConnectionProfile>, UseCaseError> {
        let mut profiles = self.repo.list().await?;
        profiles.sort_by_key(|p| p.name.to_lowercase());
        Ok(profiles)
    }
}

pub struct DeleteConnection {
    repo: Arc<dyn ConnectionRepository>,
    secrets: Arc<dyn SecretStore>,
    gate: Gate,
}

impl DeleteConnection {
    pub fn new(repo: Arc<dyn ConnectionRepository>, secrets: Arc<dyn SecretStore>) -> Self {
        let gate = Gate::open(secrets.clone());
        Self {
            repo,
            secrets,
            gate,
        }
    }

    pub(crate) fn with_gate(mut self, gate: Gate) -> Self {
        self.gate = gate;
        self
    }

    /// Deletes the profile and its stored secret. Deleting an unknown id is not an error.
    pub async fn execute(&self, id: ConnectionId) -> Result<(), UseCaseError> {
        refuse_declared(&self.gate, id)?;
        match self.repo.get(id).await {
            Ok(profile) => {
                if let Some(key) = &own_secret(&profile) {
                    self.secrets.delete(key).await?;
                }
            }
            Err(StorageError::NotFound) => return Ok(()),
            Err(e) => return Err(e.into()),
        }
        self.repo.delete(id).await?;
        Ok(())
    }
}

async fn connect(
    drivers: &DriverRegistry,
    gate: &Gate,
    profile: &ConnectionProfile,
    password: Option<SecretString>,
) -> Result<Box<dyn DbSession>, UseCaseError> {
    gate.allow(profile)?;
    let driver = drivers
        .get(&profile.driver_kind)
        .ok_or_else(|| UseCaseError::UnknownDriver(profile.driver_kind.clone()))?;
    let password = gate.password(profile, password).await?;
    Ok(driver.connect(profile, password).await?)
}

pub struct TestConnection {
    drivers: Arc<DriverRegistry>,
    gate: Gate,
}

impl TestConnection {
    pub fn new(drivers: Arc<DriverRegistry>, secrets: Arc<dyn SecretStore>) -> Self {
        let gate = Gate::open(secrets);
        Self { drivers, gate }
    }

    pub(crate) fn with_gate(mut self, gate: Gate) -> Self {
        self.gate = gate;
        self
    }

    /// Connects and immediately closes. A declared connection is tested as it is declared,
    /// whatever `profile` says, so that its password only ever goes to its own server. `password` overrides the stored secret, so unsaved
    /// profiles can be tested from the editor form.
    pub async fn execute(
        &self,
        profile: &ConnectionProfile,
        password: Option<SecretString>,
    ) -> Result<(), UseCaseError> {
        let (profile, password) = match self.gate.declared.get(profile.id) {
            Some(declared) => (declared.clone(), None),
            None => (from_front_end(profile.clone(), &self.gate)?, password),
        };
        profile.validate()?;
        let session = connect(&self.drivers, &self.gate, &profile, password).await?;
        session.close().await;
        Ok(())
    }
}

pub struct OpenSession {
    repo: Arc<dyn ConnectionRepository>,
    drivers: Arc<DriverRegistry>,
    gate: Gate,
}

impl OpenSession {
    pub fn new(
        repo: Arc<dyn ConnectionRepository>,
        drivers: Arc<DriverRegistry>,
        secrets: Arc<dyn SecretStore>,
    ) -> Self {
        let gate = Gate::open(secrets);
        Self {
            repo,
            drivers,
            gate,
        }
    }

    pub(crate) fn with_gate(mut self, gate: Gate) -> Self {
        self.gate = gate;
        self
    }

    pub async fn execute(&self, id: ConnectionId) -> Result<Box<dyn DbSession>, UseCaseError> {
        Ok(self.execute_with_profile(id).await?.1)
    }

    /// Opens the session and also returns the profile it was opened from, so callers can apply
    /// per-connection settings such as read-only mode.
    pub async fn execute_with_profile(
        &self,
        id: ConnectionId,
    ) -> Result<(ConnectionProfile, Box<dyn DbSession>), UseCaseError> {
        self.execute_in(id, None).await
    }

    /// Like [`Self::execute_with_profile`], in the named database of the server instead of the
    /// profile's default one. Ignored by engines with a single database, where the profile's
    /// `database` is the file itself.
    pub async fn execute_in(
        &self,
        id: ConnectionId,
        database: Option<String>,
    ) -> Result<(ConnectionProfile, Box<dyn DbSession>), UseCaseError> {
        let mut profile = match self.repo.get(id).await {
            Ok(p) => p,
            Err(StorageError::NotFound) => return Err(UseCaseError::ConnectionNotFound(id)),
            Err(e) => return Err(e.into()),
        };
        let single = self
            .drivers
            .get(&profile.driver_kind)
            .is_some_and(|d| d.dialect().databases == DatabaseModel::Single);
        if let Some(database) = database.filter(|_| !single) {
            profile.database = Some(database);
        }
        let session = connect(&self.drivers, &self.gate, &profile, None).await?;
        Ok((profile, session))
    }
}

/// Remembers the database a connection starts in.
pub struct SetDefaultDatabase {
    repo: Arc<dyn ConnectionRepository>,
    /// Declared connections are refused.
    declared: Arc<crate::declared::DeclaredConnections>,
}

impl SetDefaultDatabase {
    pub fn new(repo: Arc<dyn ConnectionRepository>) -> Self {
        Self {
            repo,
            declared: Arc::default(),
        }
    }

    pub(crate) fn with_gate(mut self, gate: Gate) -> Self {
        self.declared = gate.declared;
        self
    }

    pub async fn execute(
        &self,
        id: ConnectionId,
        database: String,
    ) -> Result<ConnectionProfile, UseCaseError> {
        if let Some(p) = self.declared.get(id) {
            return Err(UseCaseError::Blocked(format!(
                "`{}` is declared in fathom.toml: change its database there.",
                p.name
            )));
        }
        let mut profile = match self.repo.get(id).await {
            Ok(p) => p,
            Err(StorageError::NotFound) => return Err(UseCaseError::ConnectionNotFound(id)),
            Err(e) => return Err(e.into()),
        };
        profile.database = Some(database);
        self.repo.save(profile.clone()).await?;
        Ok(profile)
    }
}

#[derive(Default)]
pub struct CloseSession;

impl CloseSession {
    pub async fn execute(&self, session: Box<dyn DbSession>) {
        session.close().await;
    }
}
