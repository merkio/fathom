//! The S3 adapter against SeaweedFS, a real object store (needs Docker).
#![cfg(feature = "containers")]
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use common::{contract_fixture, seaweedfs, stored_encryption};
use test_support::storage_contract::{StorageCapabilities, run_file_storage_contract};

#[tokio::test(flavor = "multi_thread")]
async fn seaweedfs_passes_the_storage_contract() {
    let e = seaweedfs().await;
    let fixture = contract_fixture(&e, StorageCapabilities::default()).await;
    run_file_storage_contract(&fixture).await;
}

/// SeaweedFS encrypts with its own key (SSE-S3). SSE-KMS needs an external key service, so only
/// moto checks it.
#[tokio::test(flavor = "multi_thread")]
async fn server_side_encryption_with_the_stores_own_key() {
    let e = seaweedfs().await;
    assert_eq!(
        stored_encryption(&e, &[("sse", "AES256")]).await,
        [Some("AES256".to_owned()), Some("AES256".to_owned())]
    );
}
