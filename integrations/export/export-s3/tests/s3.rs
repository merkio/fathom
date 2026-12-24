//! The S3 adapter against the moto emulator (or the endpoint in `FATHOM_TEST_S3_*`); see
//! `common/mod.rs`.
#![cfg(feature = "integration")]
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use common::{contract_fixture, moto, storage, stored_encryption, unique_prefix};
use ports::FileStorageError;
use ports::storage::write_file;
use test_support::storage_contract::{StorageCapabilities, run_file_storage_contract};

#[tokio::test(flavor = "multi_thread")]
async fn moto_passes_the_storage_contract() {
    let e = moto().await;
    // moto checks `If-None-Match` and then writes without a lock, so two writes finishing at
    // the same moment can both succeed there. AWS and SeaweedFS (see seaweedfs.rs, which
    // checks it) refuse one of them.
    let capabilities = StorageCapabilities {
        exclusive_small_writes: false,
        exclusive_large_writes: false,
    };
    let fixture = contract_fixture(&e, capabilities).await;
    run_file_storage_contract(&fixture).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn files_are_written_under_the_prefix() {
    let e = moto().await;
    let prefix = unique_prefix();
    let d = storage(&e, &e.bucket, &prefix, &[]);
    let at = write_file(d.as_ref(), "exports/customers.csv", b"id\r\n1\r\n")
        .await
        .expect("write");
    assert_eq!(
        at,
        format!("s3://{}/{prefix}/exports/customers.csv", e.bucket)
    );
    let head = common::client(&e)
        .await
        .head_object()
        .bucket(&e.bucket)
        .key(format!("{prefix}/exports/customers.csv"))
        .send()
        .await;
    assert!(head.is_ok());
}

#[tokio::test(flavor = "multi_thread")]
async fn server_side_encryption_is_asked_for_on_every_write() {
    let e = moto().await;
    assert_eq!(
        stored_encryption(&e, &[("sse", "AES256")]).await,
        [Some("AES256".to_owned()), Some("AES256".to_owned())]
    );
    assert_eq!(
        stored_encryption(&e, &[("sse", "aws:kms")]).await,
        [Some("aws:kms".to_owned()), Some("aws:kms".to_owned())]
    );
    let key = [("sse", "aws:kms"), ("sse_kms_key_id", "alias/fathom-test")];
    assert_eq!(
        stored_encryption(&e, &key).await,
        [Some("aws:kms".to_owned()), Some("aws:kms".to_owned())]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_missing_bucket_is_reported_not_swallowed() {
    let e = moto().await;
    let d = storage(&e, "fathom-no-such-bucket-xyz", "", &[]);
    assert!(write_file(d.as_ref(), "a.csv", b"1").await.is_err());
    assert!(d.test().await.is_err());
    assert!(matches!(
        d.list("", 10).await,
        Err(FileStorageError::Invalid(_))
    ));
}
