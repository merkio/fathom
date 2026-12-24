//! The formats a result can be exported in. Where the file goes is the business of
//! [`crate::storage`].

use std::io;
use std::sync::Arc;

use domain::QueryResult;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ExportFormat {
    Csv,
    Json,
    /// `INSERT` statements, one per row (for loading the data elsewhere; never run by Fathom).
    Sql,
    /// Apache Parquet (binary; column types are inferred from the values).
    Parquet,
}

impl ExportFormat {
    pub fn extension(self) -> &'static str {
        match self {
            ExportFormat::Csv => "csv",
            ExportFormat::Json => "json",
            ExportFormat::Sql => "sql",
            ExportFormat::Parquet => "parquet",
        }
    }
}

/// Turns a whole result into the bytes of one binary format. Implemented by adapters (for
/// example `export-parquet`), so format libraries stay out of this crate.
pub trait ResultEncoder: Send + Sync {
    /// The format this encoder produces.
    fn format(&self) -> ExportFormat;
    fn encode(&self, result: &QueryResult) -> io::Result<Vec<u8>>;
}

/// The binary encoders registered at start-up. CSV, JSON and SQL are built in; a format that
/// needs an encoder fails with `Unsupported` when none is registered.
#[derive(Clone, Default)]
pub struct Encoders(Vec<Arc<dyn ResultEncoder>>);

impl Encoders {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register(&mut self, encoder: Arc<dyn ResultEncoder>) {
        self.0.retain(|e| e.format() != encoder.format());
        self.0.push(encoder);
    }

    pub fn get(&self, format: ExportFormat) -> Option<&Arc<dyn ResultEncoder>> {
        self.0.iter().find(|e| e.format() == format)
    }
}
