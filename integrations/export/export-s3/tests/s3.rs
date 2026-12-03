//! Runs the S3 destination against a real or emulated S3 endpoint.
//!
//! Enable `--features containers` to start the moto S3 emulator through Docker
//! (`FATHOM_TEST_IMAGE_TAG` picks the release), or `--features integration` and set `FATHOM_TEST_S3_ENDPOINT` (for example
//! `http://127.0.0.1:5000` for moto or `http://127.0.0.1:9090` for S3Mock) and
//! `FATHOM_TEST_S3_BUCKET` (must exist). Optional: `FATHOM_TEST_S3_ACCESS_KEY` /
//! `FATHOM_TEST_S3_SECRET_KEY` (default `test`/`test`) and `FATHOM_TEST_S3_REGION`.
#![cfg(feature = "integration")]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::BTreeMap;

use export_s3::S3Factory;
use ports::{DestinationConfig, DestinationFactory, ExportError};
use secrecy::SecretString;

/// Where the tests talk to: an endpoint from the environment, or a moto container.
struct Endpoint {
    url: String,
    bucket: String,
    access_key: String,
    secret_key: String,
    region: String,
    _container: Option<Box<dyn std::any::Any>>,
}

async fn endpoint() -> Endpoint {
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
    started().await
}

#[cfg(feature = "containers")]
async fn started() -> Endpoint {
    use testcontainers_modules::testcontainers::core::{IntoContainerPort, WaitFor};
    use testcontainers_modules::testcontainers::runners::AsyncRunner;
    use testcontainers_modules::testcontainers::{GenericImage, ImageExt};

    // moto: an S3 emulator (MinIO no longer publishes container images). The adapter under test
    // is the official AWS SDK. `FATHOM_TEST_IMAGE_TAG` picks the moto release.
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
        _container: Some(Box::new(container)),
    };
    create_bucket(&endpoint).await;
    endpoint
}

#[cfg(not(feature = "containers"))]
async fn started() -> Endpoint {
    panic!("set FATHOM_TEST_S3_ENDPOINT (and friends) or enable the `containers` feature");
}

#[cfg(feature = "containers")]
async fn create_bucket(e: &Endpoint) {
    use aws_config::BehaviorVersion;
    use aws_sdk_s3::config::{Credentials, Region};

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
    aws_sdk_s3::Client::from_conf(config)
        .create_bucket()
        .bucket(&e.bucket)
        .send()
        .await
        .expect("create bucket");
}

fn destination_for(
    e: &Endpoint,
    bucket: &str,
    prefix: &str,
) -> std::sync::Arc<dyn ports::ExportDestination> {
    let mut settings = BTreeMap::new();
    settings.insert("bucket".to_owned(), bucket.to_owned());
    settings.insert("endpoint".to_owned(), e.url.clone());
    settings.insert("region".to_owned(), e.region.clone());
    settings.insert("prefix".to_owned(), prefix.to_owned());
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
        .create(&DestinationConfig {
            name: "integration".into(),
            kind: "s3".into(),
            settings,
            secrets,
        })
        .expect("destination")
}

/// The destination, and the endpoint it talks to (keep it alive: it owns the container).
async fn destination(prefix: &str) -> (std::sync::Arc<dyn ports::ExportDestination>, Endpoint) {
    let e = endpoint().await;
    (destination_for(&e, &e.bucket, prefix), e)
}

/// A prefix that no earlier run used.
fn unique_prefix() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    format!("fathom-test/{}-{nanos}", std::process::id())
}

#[tokio::test(flavor = "multi_thread")]
async fn the_connection_test_passes_and_leaves_no_files_that_matter() {
    let (d, _endpoint) = destination(&unique_prefix()).await;
    d.test().await.expect("test");
}

#[tokio::test(flavor = "multi_thread")]
async fn files_are_written_under_the_prefix_and_never_overwritten() {
    let (d, _endpoint) = destination(&unique_prefix()).await;
    let at = d
        .put("exports/customers.csv", b"id\r\n1\r\n".to_vec())
        .await
        .expect("put");
    assert!(
        at.starts_with("s3://") && at.ends_with("/exports/customers.csv"),
        "{at}"
    );

    let again = d.put("exports/customers.csv", b"other".to_vec()).await;
    assert!(
        matches!(again, Err(ExportError::AlreadyExists(_))),
        "{again:?}"
    );

    // A different name in the same folder is fine.
    d.put("exports/orders.csv", b"x".to_vec())
        .await
        .expect("second file");
}

#[tokio::test(flavor = "multi_thread")]
async fn paths_leaving_the_prefix_are_refused_before_any_request() {
    let (d, _endpoint) = destination(&unique_prefix()).await;
    for bad in ["../x.csv", "/x.csv", "a/../../x.csv", ""] {
        assert!(
            matches!(d.put(bad, vec![1]).await, Err(ExportError::Invalid(_))),
            "{bad:?}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_missing_bucket_is_reported_not_swallowed() {
    let e = endpoint().await;
    let d = destination_for(&e, "fathom-no-such-bucket-xyz", "");
    assert!(d.put("a.csv", vec![1]).await.is_err());
    assert!(d.test().await.is_err());
}
