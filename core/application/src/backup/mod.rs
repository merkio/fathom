//! How a backup lies in storage: its folder, its manifest and the stream of its data file.
//!
//! One folder per backup, `<folder>/<connection>/<database>/<UTC time>/`, with the data file and
//! a manifest that is written last. Backups are found by their manifests alone, so another
//! installation of Fathom reads them too.

mod layout;
mod stream;

pub use layout::{data_path, manifest_path, parse_manifest, safe_segment, timestamp};
pub use stream::{StorageSink, StorageSource, Stored};
