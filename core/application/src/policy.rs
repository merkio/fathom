//! What a front end may ask of the machine the use cases run on.
//!
//! The desktop app runs on the user's own machine and allows everything. A hosted server
//! (`fathom-server`) serves browsers and remote front ends, so whatever a front end sends, also
//! a hand-written message, must not reach the server's own files, programs or credentials. Every
//! such rule is here; the use cases ask this object and never decide on their own.
//!
//! The server's `fathom.toml` is written by whoever runs the server, so what is *declared* there
//! is trusted more than what a front end sends.

use std::collections::BTreeMap;

use domain::{ConnectionProfile, DriverKind};

/// Database kinds whose "server" is a file on the machine.
const FILE_DATABASES: &[&str] = &["sqlite"];
/// The one storage kind a front end of a hosted server may add, edit and test.
const HOSTED_FRONT_END_STORAGE: &str = "s3";
/// Fields of the storage form a hosted server refuses from a front end: a profile of the AWS
/// files is read from the server's disk and may run a program (`credential_process`).
const HOSTED_BLOCKED_FIELDS: &[&str] = &["profile"];
/// Fields a hosted server requires from a front end: without them the server's own AWS
/// credentials (environment, files, instance role) would be used, and sent to whatever endpoint
/// the front end named.
const HOSTED_REQUIRED_FIELDS: &[&str] = &["access_key_id", "secret_access_key"];

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Policy {
    /// The user's own machine: no restrictions.
    #[default]
    Desktop,
    /// A server that front ends reach over the network.
    Hosted,
}

/// Whether a connection option names something on the machine (a certificate file, a socket).
fn names_a_file(option: &str) -> bool {
    let key = option.trim().to_ascii_lowercase();
    (key.starts_with("ssl") && key != "sslmode")
        || ["file", "path", "socket", "dir"]
            .iter()
            .any(|part| key.contains(part))
}

/// A host name or an IP address, and not a socket path or a piece of a URL.
fn is_host_name(host: &str) -> bool {
    host.chars()
        .all(|c| c.is_alphanumeric() || matches!(c, '.' | '-' | '_' | ':' | '[' | ']' | '%'))
}

impl Policy {
    pub fn is_hosted(self) -> bool {
        self == Policy::Hosted
    }

    /// Whether connections of this kind may be opened at all.
    pub fn driver(self, kind: &DriverKind) -> Result<(), String> {
        if self.is_hosted() && FILE_DATABASES.contains(&kind.as_str()) {
            return Err(format!(
                "This server does not open `{}` connections: they are files on the server.",
                kind.as_str()
            ));
        }
        Ok(())
    }

    /// A profile that came from a front end, now or earlier (saved profiles included).
    pub fn front_end_profile(self, profile: &ConnectionProfile) -> Result<(), String> {
        self.driver(&profile.driver_kind)?;
        if !self.is_hosted() {
            return Ok(());
        }
        if !is_host_name(profile.host.trim()) {
            return Err(
                "Enter a host name or IP address: this server does not connect to socket paths."
                    .into(),
            );
        }
        if let Some(key) = profile
            .options
            .iter()
            .find(|(k, v)| names_a_file(k) && !v.trim().is_empty())
            .map(|(k, _)| k)
        {
            return Err(format!(
                "The option `{key}` names something on the server, which a front end may not do. \
                 Declare the connection in the server's fathom.toml to use it."
            ));
        }
        Ok(())
    }

    /// Whether a password the front end did not give must not be taken from the server's
    /// environment or password files (libpq and sqlx read `PGPASSWORD`): an empty one is sent
    /// instead.
    pub fn blocks_ambient_passwords(self) -> bool {
        self.is_hosted()
    }

    /// A storage destination declared in `fathom.toml`.
    pub fn declared_storage(self, kind: &str) -> Result<(), String> {
        if self.is_hosted() && kind == "local" {
            return Err(
                "This server does not use local folders, not even declared ones. Use S3, or a \
                 mounted share declared as `nfs` or `smb`."
                    .into(),
            );
        }
        Ok(())
    }

    /// Whether a front end may add, edit, test and use a storage connection of this kind.
    pub fn front_end_storage_kind(self, kind: &str) -> Result<(), String> {
        if !self.is_hosted() || kind == HOSTED_FRONT_END_STORAGE {
            return Ok(());
        }
        Err(match kind {
            "local" => "This server does not use local folders: add an S3 connection instead.",
            "nfs" | "smb" => {
                "On this server, `nfs` and `smb` destinations must be declared in fathom.toml."
            }
            _ => "This server only accepts S3 connections from a front end.",
        }
        .into())
    }

    /// The settings and secrets of a storage connection that came from a front end.
    pub fn front_end_storage(
        self,
        kind: &str,
        settings: &BTreeMap<String, String>,
        has_secret: impl Fn(&str) -> bool,
    ) -> Result<(), String> {
        self.front_end_storage_kind(kind)?;
        if !self.is_hosted() {
            return Ok(());
        }
        if let Some(field) = HOSTED_BLOCKED_FIELDS
            .iter()
            .find(|f| settings.get(**f).is_some_and(|v| !v.trim().is_empty()))
        {
            return Err(format!(
                "`{field}` reads the server's files, so a front end may not set it. Declare the \
                 destination in fathom.toml to use it."
            ));
        }
        if !HOSTED_REQUIRED_FIELDS.iter().all(|f| has_secret(f)) {
            return Err(
                "Enter an access key id and a secret access key: this server's own AWS \
                 credentials are only for destinations declared in fathom.toml."
                    .into(),
            );
        }
        Ok(())
    }

    /// Whether the storage form offers a field.
    pub fn offers_storage_field(self, field: &str) -> bool {
        !(self.is_hosted() && HOSTED_BLOCKED_FIELDS.contains(&field))
    }

    /// Whether the storage form must have a field filled in.
    pub fn requires_storage_field(self, field: &str) -> bool {
        self.is_hosted() && HOSTED_REQUIRED_FIELDS.contains(&field)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile(host: &str, options: &[(&str, &str)]) -> ConnectionProfile {
        let mut p = ConnectionProfile::new("p", DriverKind::new("postgres"), host);
        for (k, v) in options {
            p.options.insert((*k).into(), (*v).into());
        }
        p
    }

    #[test]
    fn the_desktop_allows_everything() {
        let p = profile("/var/run/postgresql", &[("sslrootcert", "/etc/passwd")]);
        assert!(Policy::Desktop.front_end_profile(&p).is_ok());
        assert!(Policy::Desktop.driver(&DriverKind::new("sqlite")).is_ok());
        for kind in ["local", "nfs", "smb", "s3"] {
            assert!(Policy::Desktop.declared_storage(kind).is_ok());
            assert!(
                Policy::Desktop
                    .front_end_storage(kind, &BTreeMap::new(), |_| false)
                    .is_ok()
            );
        }
    }

    #[test]
    fn a_hosted_server_refuses_files_sockets_and_sqlite() {
        let hosted = Policy::Hosted;
        for key in [
            "sslrootcert",
            "sslcert",
            "sslkey",
            "SSLKEY",
            " sslcrl ",
            "ssl_ca",
            "passfile",
            "socket",
            "plugin_dir",
        ] {
            let e = hosted.front_end_profile(&profile("db", &[(key, "/etc/x")]));
            assert!(e.is_err(), "{key}");
        }
        let fine = profile(
            "db.internal",
            &[
                ("sslmode", "verify-full"),
                ("secure", "true"),
                ("sslrootcert", " "),
            ],
        );
        assert!(hosted.front_end_profile(&fine).is_ok());
        for host in ["::1", "[::1]", "10.0.0.1", "bücher.example", "fe80::1%eth0"] {
            assert!(
                hosted.front_end_profile(&profile(host, &[])).is_ok(),
                "{host}"
            );
        }
        for host in ["/tmp", "\\\\.\\pipe\\x", "a/b", "h?x=1", "user@h", "a,b"] {
            assert!(
                hosted.front_end_profile(&profile(host, &[])).is_err(),
                "{host}"
            );
        }
        assert!(hosted.driver(&DriverKind::new("sqlite")).is_err());
    }

    #[test]
    fn a_hosted_server_takes_only_s3_with_its_own_keys_from_a_front_end() {
        let hosted = Policy::Hosted;
        for kind in ["local", "nfs", "smb", "other"] {
            assert!(hosted.front_end_storage_kind(kind).is_err(), "{kind}");
        }
        assert!(hosted.declared_storage("local").is_err());
        assert!(hosted.declared_storage("nfs").is_ok());
        let none = BTreeMap::new();
        assert!(hosted.front_end_storage("s3", &none, |_| true).is_ok());
        assert!(hosted.front_end_storage("s3", &none, |_| false).is_err());
        let profile = BTreeMap::from([("profile".to_owned(), "prod".to_owned())]);
        assert!(hosted.front_end_storage("s3", &profile, |_| true).is_err());
    }
}
