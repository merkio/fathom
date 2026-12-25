//! The one way from a connection profile to its server: what may be connected to, and with
//! which password. Sessions, connection tests and backups all come through here.

use std::sync::Arc;

use domain::{ConnectionProfile, SecretRef};
use secrecy::SecretString;

use crate::declared::DeclaredConnections;
use crate::error::UseCaseError;
use crate::policy::Policy;
use crate::ports::SecretStore;

#[derive(Clone)]
pub(crate) struct Gate {
    pub policy: Policy,
    pub declared: Arc<DeclaredConnections>,
    pub secrets: Arc<dyn SecretStore>,
}

/// The only secret a profile may refer to is its own, so that a made-up reference cannot send
/// someone else's password or an API key to a server of the sender's choice.
pub(crate) fn own_secret(profile: &ConnectionProfile) -> Option<SecretRef> {
    let own = SecretRef::for_connection(profile.id);
    profile.secret_ref.clone().filter(|r| *r == own)
}

impl Gate {
    /// A gate with no rules and nothing declared.
    pub(crate) fn open(secrets: Arc<dyn SecretStore>) -> Self {
        Self {
            policy: Policy::Desktop,
            declared: Arc::default(),
            secrets,
        }
    }

    /// Whether `profile`, as it is in the repository, may be connected to.
    pub(crate) fn allow(&self, profile: &ConnectionProfile) -> Result<(), UseCaseError> {
        if self.declared.get(profile.id).is_some() {
            self.policy.driver(&profile.driver_kind)
        } else {
            self.policy.front_end_profile(profile)
        }
        .map_err(UseCaseError::Blocked)
    }

    /// The password to connect with: `typed`, else the declared or stored one.
    pub(crate) async fn password(
        &self,
        profile: &ConnectionProfile,
        typed: Option<SecretString>,
    ) -> Result<Option<SecretString>, UseCaseError> {
        if self.declared.get(profile.id).is_some() {
            // Without one, the server's own (environment, password files) may apply: the
            // operator declared where it goes.
            return Ok(self.declared.password(profile.id).cloned());
        }
        let password = match (typed, own_secret(profile)) {
            (Some(p), _) => Some(p),
            (None, Some(key)) => self.secrets.get(&key).await?,
            (None, None) => None,
        };
        Ok(password.or_else(|| {
            self.policy
                .blocks_ambient_passwords()
                .then(|| SecretString::from(String::new()))
        }))
    }
}
