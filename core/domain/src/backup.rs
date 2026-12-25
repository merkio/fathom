//! Backups of one database: what can be asked for and what the manifest beside a backup says.
//! Engine and format names are open strings, so a new database never touches this crate.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// The newest manifest format this build writes and reads.
pub const MANIFEST_FORMAT: u32 = 1;

/// The name of the manifest inside a backup's folder.
pub const MANIFEST_FILE: &str = "manifest.json";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BackupContent {
    /// Definitions and data.
    #[default]
    Full,
    SchemaOnly,
    DataOnly,
}

impl BackupContent {
    pub const ALL: [BackupContent; 3] = [Self::Full, Self::SchemaOnly, Self::DataOnly];

    pub fn label(self) -> &'static str {
        match self {
            Self::Full => "Schema and data",
            Self::SchemaOnly => "Schema only",
            Self::DataOnly => "Data only",
        }
    }
}

/// A table (or view) of a database. `schema` is the database itself where an engine has no
/// schemas of its own.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct TableName {
    pub schema: String,
    pub name: String,
}

impl TableName {
    pub fn new(schema: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            schema: schema.into(),
            name: name.into(),
        }
    }
}

/// One way an engine can write a backup.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DumpFormat {
    /// Stored in the manifest.
    pub id: String,
    pub label: String,
    /// The name of the data file (without `.gz`).
    pub file_name: String,
    /// The data file is gzipped on top of what the engine writes.
    pub gzip: bool,
}

impl DumpFormat {
    pub fn new(id: &str, label: &str, file_name: &str, gzip: bool) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            file_name: file_name.into(),
            gzip,
        }
    }

    pub fn data_file(&self) -> String {
        if self.gzip {
            format!("{}.gz", self.file_name)
        } else {
            self.file_name.clone()
        }
    }
}

/// What an engine supports. A front end offers only this.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupCapabilities {
    pub contents: Vec<BackupContent>,
    pub choose_tables: bool,
    /// The first is the default.
    pub formats: Vec<DumpFormat>,
    /// Restoring can also restore owners and privileges (off by default).
    pub restore_owners: bool,
    /// Things to tell the user when backing up.
    pub notes: Vec<String>,
}

/// What is written beside a backup, last: without it a backup is incomplete. It holds no host
/// names, user names or secrets.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    pub format_version: u32,
    /// The kind of server the backup was made from ("postgres", "mariadb", ...).
    pub engine: String,
    pub server_version: String,
    /// The dump tool and its version, where one was used.
    pub tool_version: Option<String>,
    pub fathom_version: String,
    pub database: String,
    pub content: BackupContent,
    /// The chosen tables; empty means the whole database.
    #[serde(default)]
    pub tables: Vec<TableName>,
    /// When the backup was made, UTC, RFC 3339.
    pub created_at: String,
    /// The [`DumpFormat::id`].
    pub dump_format: String,
    /// The data file, in the manifest's folder.
    pub data_file: String,
    /// Bytes of the data file. Text in messages, a number in `manifest.json`.
    #[serde(with = "crate::wire::text_or_number")]
    pub size: u64,
    /// Of the data file, lower-case hex.
    pub sha256: String,
    /// What the engine needs to restore (character set, encoding, ...).
    #[serde(default)]
    pub properties: BTreeMap<String, String>,
    #[serde(default)]
    pub warnings: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_compressed_format_names_its_file_so() {
        assert_eq!(
            DumpFormat::new("sql", "SQL", "dump.sql", true).data_file(),
            "dump.sql.gz"
        );
        assert_eq!(
            DumpFormat::new("custom", "Custom", "dump.pgdump", false).data_file(),
            "dump.pgdump"
        );
    }
}
