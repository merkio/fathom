//! Runs the shared `FileStorage` contract against folders.
#![allow(clippy::expect_used)] // test helpers

use std::path::Path;
use std::sync::Arc;

use export_local::FolderStorage;
use test_support::storage_contract::{
    StorageCapabilities, StorageFixture, run_file_storage_contract,
};

/// Temporary files of unfinished writes anywhere under `dir`.
fn partial_files(dir: &Path) -> usize {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    entries
        .flatten()
        .map(|e| {
            if e.path().is_dir() {
                partial_files(&e.path())
            } else {
                usize::from(e.file_name().to_string_lossy().starts_with(".fathom-"))
            }
        })
        .sum()
}

async fn run(kind: &'static str, must_exist: bool) {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().to_path_buf();
    let fixture = StorageFixture {
        storage: Arc::new(FolderStorage::new(kind, root.clone(), must_exist)),
        leftovers: Box::new(move || {
            let n = partial_files(&root);
            Box::pin(async move { n })
        }),
        sleep: Box::new(|d| Box::pin(tokio::time::sleep(d))),
        capabilities: StorageCapabilities::default(),
    };
    run_file_storage_contract(&fixture).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_local_folder_passes_the_storage_contract() {
    run("local", false).await;
}

/// NFS and SMB are folders the operating system mounts; a mounted one is tested as a folder.
#[tokio::test(flavor = "multi_thread")]
async fn a_mounted_share_passes_the_storage_contract() {
    run("smb", true).await;
}
