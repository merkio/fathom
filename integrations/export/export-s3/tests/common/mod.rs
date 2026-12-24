//! Where the S3 tests talk to.
//!
//! Enable `--features containers` to start the server through Docker: the moto S3 emulator
//! (`FATHOM_TEST_IMAGE_TAG` picks the release) or SeaweedFS (`FATHOM_TEST_SEAWEEDFS_TAG`). Or
//! enable `--features integration` and set `FATHOM_TEST_S3_ENDPOINT` (for example
//! `http://127.0.0.1:5000`) and `FATHOM_TEST_S3_BUCKET` (must exist), which then stands in for
//! moto. Optional: `FATHOM_TEST_S3_ACCESS_KEY` / `FATHOM_TEST_S3_SECRET_KEY` (default
//! `test`/`test`) and `FATHOM_TEST_S3_REGION`.
#![allow(dead_code, clippy::unwrap_used, clippy::expect_used)]

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use aws_config::BehaviorVersion;
use aws_sdk_s3::Client;
use aws_sdk_s3::config::{Credentials, Region};
use export_s3::S3Factory;
use ports::{FileStorage, FileStorageConfig, FileStorageFactory};
use secrecy::SecretString;
use test_support::storage_contract::{StorageCapabilities, StorageFixture};

#[derive(Clone)]
pub struct Endpoint {
    pub url: String,
    pub bucket: String,
    pub access_key: String,
    pub secret_key: String,
    pub region: String,
    _container: Option<Arc<dyn std::any::Any + Send + Sync>>,
}

pub async fn moto() -> Endpoint {
    let var = |k: &str, d: &str| std::env::var(k).unwrap_or_else(|_| d.to_owned());
    if let Ok(url) = std::env::var("FATHOM_TEST_S3_ENDPOINT") {
        return Endpoint {
            url,
            bucket: std::env::var("FATHOM_TEST_S3_BUCKET")
                .expect("set FATHOM_TEST_S3_BUCKET to an existing bucket"),
            access_key: var("FATHOM_TEST_S3_ACCESS_KEY", "test"),
            secret_key: var("FATHOM_TEST_S3_SECRET_KEY", "test"),
            region: var("FATHOM_TEST_S3_REGION", "us-east-1"),
            _container: None,
        };
    }
    started_moto().await
}

#[cfg(feature = "containers")]
async fn started_moto() -> Endpoint {
    use testcontainers_modules::testcontainers::core::{IntoContainerPort, WaitFor};
    use testcontainers_modules::testcontainers::runners::AsyncRunner;
    use testcontainers_modules::testcontainers::{GenericImage, ImageExt};

    // moto: an S3 emulator (MinIO no longer publishes container images).
    let tag = std::env::var("FATHOM_TEST_IMAGE_TAG").unwrap_or_else(|_| "latest".into());
    let container = GenericImage::new("motoserver/moto", "latest")
        .with_exposed_port(5000.tcp())
        .with_wait_for(WaitFor::message_on_stderr("Running on all addresses"))
        .with_tag(tag)
        .start()
        .await
        .expect("start moto container");
    let port = container
        .get_host_port_ipv4(5000)
        .await
        .expect("mapped port");
    let endpoint = Endpoint {
        url: format!("http://127.0.0.1:{port}"),
        bucket: "fathom-test".into(),
        access_key: "test".into(),
        secret_key: "test".into(),
        region: "us-east-1".into(),
        _container: Some(Arc::new(container)),
    };
    create_bucket(&endpoint).await;
    endpoint
}

#[cfg(not(feature = "containers"))]
async fn started_moto() -> Endpoint {
    panic!("set FATHOM_TEST_S3_ENDPOINT (and friends) or enable the `containers` feature");
}

/// SeaweedFS with its S3 gateway: a real object store, unlike an emulator.
#[cfg(feature = "containers")]
pub async fn seaweedfs() -> Endpoint {
    use testcontainers_modules::testcontainers::core::{IntoContainerPort, WaitFor};
    use testcontainers_modules::testcontainers::runners::AsyncRunner;
    use testcontainers_modules::testcontainers::{GenericImage, ImageExt};

    let tag = std::env::var("FATHOM_TEST_SEAWEEDFS_TAG").unwrap_or_else(|_| "latest".into());
    let container = GenericImage::new("chrislusf/seaweedfs", "latest")
        .with_exposed_port(8333.tcp())
        .with_wait_for(WaitFor::message_on_stderr("Start Seaweed S3 API Server"))
        .with_tag(tag)
        .with_cmd(["server", "-s3", "-dir=/data"])
        .with_env_var("AWS_ACCESS_KEY_ID", "test")
        .with_env_var("AWS_SECRET_ACCESS_KEY", "test")
        // Without a key SeaweedFS refuses server-side encryption.
        .with_env_var("WEED_S3_SSE_KEK", "0123456789abcdef".repeat(4))
        .start()
        .await
        .expect("start seaweedfs container");
    let port = container
        .get_host_port_ipv4(8333)
        .await
        .expect("mapped port");
    let endpoint = Endpoint {
        url: format!("http://127.0.0.1:{port}"),
        bucket: "fathom-test".into(),
        access_key: "test".into(),
        secret_key: "test".into(),
        region: "us-east-1".into(),
        _container: Some(Arc::new(container)),
    };
    create_bucket(&endpoint).await;
    // The gateway answers before the volume server can take data.
    let storage = storage(&endpoint, &endpoint.bucket, "warm-up", &[]);
    for attempt in 0.. {
        match storage.test().await {
            Ok(()) => break,
            Err(e) if attempt == 60 => panic!("seaweedfs never became ready: {e}"),
            Err(_) => tokio::time::sleep(Duration::from_millis(500)).await,
        }
    }
    endpoint
}

/// An SDK client of the test's own, to look at what the adapter did.
pub async fn client(e: &Endpoint) -> Client {
    let http = aws_smithy_http_client::Builder::new()
        .tls_provider(aws_smithy_http_client::tls::Provider::Rustls(
            aws_smithy_http_client::tls::rustls_provider::CryptoMode::Ring,
        ))
        .build_https();
    let shared = aws_config::defaults(BehaviorVersion::latest())
        .http_client(http)
        .region(Region::new(e.region.clone()))
        .credentials_provider(Credentials::new(
            e.access_key.clone(),
            e.secret_key.clone(),
            None,
            None,
            "test",
        ))
        .load()
        .await;
    let config = aws_sdk_s3::config::Builder::from(&shared)
        .force_path_style(true)
        .endpoint_url(&e.url)
        .build();
    Client::from_conf(config)
}

#[cfg(feature = "containers")]
async fn create_bucket(e: &Endpoint) {
    let client = client(e).await;
    for attempt in 0.. {
        match client.create_bucket().bucket(&e.bucket).send().await {
            Ok(_) => break,
            Err(err) if attempt == 60 => panic!("create bucket: {err:?}"),
            Err(_) => tokio::time::sleep(Duration::from_millis(500)).await,
        }
    }
}

pub fn storage(
    e: &Endpoint,
    bucket: &str,
    prefix: &str,
    extra: &[(&str, &str)],
) -> Arc<dyn FileStorage> {
    let mut settings = BTreeMap::new();
    settings.insert("bucket".to_owned(), bucket.to_owned());
    settings.insert("endpoint".to_owned(), e.url.clone());
    settings.insert("region".to_owned(), e.region.clone());
    settings.insert("prefix".to_owned(), prefix.to_owned());
    for (k, v) in extra {
        settings.insert((*k).to_owned(), (*v).to_owned());
    }
    let mut secrets = BTreeMap::new();
    secrets.insert(
        "access_key_id".to_owned(),
        SecretString::from(e.access_key.clone()),
    );
    secrets.insert(
        "secret_access_key".to_owned(),
        SecretString::from(e.secret_key.clone()),
    );
    S3Factory
        .create(&FileStorageConfig {
            name: "integration".into(),
            kind: "s3".into(),
            settings,
            secrets,
        })
        .expect("storage")
}

/// A prefix that no earlier run used.
pub fn unique_prefix() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    format!("fathom-test/{}-{nanos}", std::process::id())
}

/// Multipart uploads under the prefix that were neither completed nor aborted.
pub async fn incomplete_uploads(client: &Client, bucket: &str, prefix: &str) -> usize {
    client
        .list_multipart_uploads()
        .bucket(bucket)
        .prefix(prefix)
        .send()
        .await
        .expect("list multipart uploads")
        .uploads()
        .len()
}

pub async fn contract_fixture(e: &Endpoint, capabilities: StorageCapabilities) -> StorageFixture {
    let prefix = unique_prefix();
    let client = client(e).await;
    let (bucket, under) = (e.bucket.clone(), prefix.clone());
    StorageFixture {
        storage: storage(e, &e.bucket, &prefix, &[]),
        leftovers: Box::new(move || {
            let (client, bucket, under) = (client.clone(), bucket.clone(), under.clone());
            Box::pin(async move { incomplete_uploads(&client, &bucket, &under).await })
        }),
        sleep: Box::new(|d| Box::pin(tokio::time::sleep(d))),
        capabilities,
    }
}

/// Writes a small and a multipart-sized file and returns the encryption each was stored with.
pub async fn stored_encryption(e: &Endpoint, settings: &[(&str, &str)]) -> Vec<Option<String>> {
    let prefix = unique_prefix();
    let storage = storage(e, &e.bucket, &prefix, settings);
    storage.test().await.expect("test with encryption");
    let client = client(e).await;
    let mut found = Vec::new();
    for (name, len) in [("small.bin", 10), ("large.bin", 9 * 1024 * 1024)] {
        let data = vec![7u8; len];
        ports::storage::write_file(storage.as_ref(), name, &data)
            .await
            .expect("write");
        let mut reader = storage.open(name).await.expect("open");
        let mut read = 0;
        while let Some(chunk) = reader.next_chunk().await.expect("read") {
            assert!(chunk.iter().all(|b| *b == 7));
            read += chunk.len();
        }
        assert_eq!(read, len);
        let head = client
            .head_object()
            .bucket(&e.bucket)
            .key(format!("{prefix}/{name}"))
            .send()
            .await
            .expect("head");
        found.push(head.server_side_encryption().map(|s| s.as_str().to_owned()));
    }
    found
}
