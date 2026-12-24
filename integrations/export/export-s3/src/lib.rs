//! Amazon S3 (and S3-compatible storage such as MinIO or SeaweedFS), using the official AWS SDK
//! for Rust.
//!
//! Settings: `bucket` (required), `region`, `prefix` (a folder prefix put in front of every
//! file), `endpoint` (for S3-compatible services), `profile` (a profile of the AWS config
//! files), `force_path_style` (defaults to true when an endpoint is set), `sse` (server-side
//! encryption: `AES256` or `aws:kms`) and `sse_kms_key_id` (with `aws:kms`; else the account's
//! default key).
//!
//! Credentials, in order: the secrets `access_key_id` / `secret_access_key` / `session_token`
//! that `app` resolved from environment variables or the config file, else the standard AWS
//! chain (environment variables, shared config and credentials files, SSO, instance roles).
//!
//! A file smaller than one part is sent with a single `PutObject`; a larger one as a multipart
//! upload, one part at a time, so memory use stays at about one part. Both are conditional
//! (`If-None-Match: *`), so an existing object is never replaced by a service that honours the
//! condition. An upload that fails or is abandoned is aborted; a process that is killed cannot
//! abort it, so a bucket lifecycle rule for incomplete multipart uploads is worth having.

use std::sync::Arc;

use async_trait::async_trait;
use aws_sdk_s3::Client;
use aws_sdk_s3::config::{Credentials, Region};
use aws_sdk_s3::error::{DisplayErrorContext, ProvideErrorMetadata, SdkError};
use aws_sdk_s3::primitives::ByteStream;
use aws_sdk_s3::types::{CompletedMultipartUpload, CompletedPart, ServerSideEncryption};
use ports::storage::{file_segments, folder_segments};
use ports::{
    FileReader, FileStorage, FileStorageConfig, FileStorageError, FileStorageFactory, FileWriter,
    Listing, StoredFile,
};
use secrecy::ExposeSecret;
use tokio::sync::OnceCell;

const MIB: usize = 1024 * 1024;
const FIRST_PART: usize = 8 * MIB;
const LARGEST_PART: usize = 1024 * MIB;
/// S3 accepts at most this many parts.
const MAX_PARTS: i32 = 10_000;

/// The size of part `number` (from 1). The total size is not known in advance, so parts grow as
/// the file does: every thousand parts the size doubles, which keeps memory at 8 MiB up to
/// 8 GiB, 64 MiB up to about 120 GiB, and lets a file of several TiB fit in the part limit.
fn part_size(number: i32) -> usize {
    let doublings = u32::try_from((number.max(1) - 1) / 1000).unwrap_or(0);
    FIRST_PART
        .saturating_mul(1 << doublings.min(20))
        .min(LARGEST_PART)
}

/// What the destination needs, kept apart from the SDK client so it can be validated and tested
/// without a network.
#[derive(Debug, Clone, PartialEq, Eq)]
struct S3Settings {
    bucket: String,
    region: Option<String>,
    prefix: String,
    endpoint: Option<String>,
    profile: Option<String>,
    force_path_style: bool,
    encryption: Option<Encryption>,
}

/// Server-side encryption asked for on every write.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Encryption {
    algorithm: ServerSideEncryption,
    kms_key_id: Option<String>,
}

fn parse_encryption(config: &FileStorageConfig) -> Result<Option<Encryption>, FileStorageError> {
    let kms_key_id = setting(config, "sse_kms_key_id");
    let algorithm = match setting(config, "sse").as_deref() {
        None | Some("none") => None,
        Some("AES256") => Some(ServerSideEncryption::Aes256),
        Some("aws:kms") => Some(ServerSideEncryption::AwsKms),
        Some(other) => {
            return Err(FileStorageError::Invalid(format!(
                "`{}`: `sse` must be AES256 or aws:kms, not `{other}`.",
                config.name
            )));
        }
    };
    if kms_key_id.is_some() && algorithm != Some(ServerSideEncryption::AwsKms) {
        return Err(FileStorageError::Invalid(format!(
            "`{}`: `sse_kms_key_id` needs `sse = \"aws:kms\"`.",
            config.name
        )));
    }
    Ok(algorithm.map(|algorithm| Encryption {
        algorithm,
        kms_key_id,
    }))
}

fn setting(config: &FileStorageConfig, key: &str) -> Option<String> {
    config
        .settings
        .get(key)
        .map(|v| v.trim().to_owned())
        .filter(|v| !v.is_empty())
}

fn parse_settings(config: &FileStorageConfig) -> Result<S3Settings, FileStorageError> {
    let bucket = setting(config, "bucket").ok_or_else(|| {
        FileStorageError::Invalid(format!(
            "`{}`: set `bucket` to the S3 bucket name.",
            config.name
        ))
    })?;
    if bucket.contains('/') || bucket.contains(char::is_whitespace) {
        return Err(FileStorageError::Invalid(format!(
            "`{}`: `bucket` is just the bucket name (no `s3://`, no slashes).",
            config.name
        )));
    }
    let endpoint = setting(config, "endpoint");
    if let Some(e) = &endpoint
        && !(e.starts_with("http://") || e.starts_with("https://"))
    {
        return Err(FileStorageError::Invalid(format!(
            "`{}`: `endpoint` must start with http:// or https://.",
            config.name
        )));
    }
    let force_path_style = match setting(config, "force_path_style").as_deref() {
        Some("true" | "1" | "yes") => true,
        Some("false" | "0" | "no") => false,
        Some(other) => {
            return Err(FileStorageError::Invalid(format!(
                "`{}`: `force_path_style` must be true or false, not `{other}`.",
                config.name
            )));
        }
        None => endpoint.is_some(),
    };
    Ok(S3Settings {
        bucket,
        region: setting(config, "region"),
        prefix: setting(config, "prefix").unwrap_or_default(),
        endpoint,
        profile: setting(config, "profile"),
        force_path_style,
        encryption: parse_encryption(config)?,
    })
}

/// `prefix` + `path`, with exactly one `/` between them and none at the start.
fn object_key(prefix: &str, path: &str) -> String {
    let prefix = prefix.trim_matches('/');
    if prefix.is_empty() {
        path.trim_start_matches('/').to_owned()
    } else {
        format!("{prefix}/{}", path.trim_start_matches('/'))
    }
}

/// Classifies an S3 error code.
fn classify(code: Option<&str>, message: String) -> FileStorageError {
    match code {
        Some(
            "AccessDenied"
            | "InvalidAccessKeyId"
            | "SignatureDoesNotMatch"
            | "ExpiredToken"
            | "InvalidToken"
            | "AllAccessDisabled",
        ) => FileStorageError::Denied(message),
        Some("NoSuchBucket" | "PermanentRedirect" | "AuthorizationHeaderMalformed") => {
            FileStorageError::Invalid(message)
        }
        _ => FileStorageError::Other(message),
    }
}

fn map_sdk_error<E, R>(e: SdkError<E, R>) -> FileStorageError
where
    E: ProvideErrorMetadata + std::error::Error + Send + Sync + 'static,
    R: std::fmt::Debug,
{
    let message = DisplayErrorContext(&e).to_string();
    match &e {
        SdkError::DispatchFailure(_) | SdkError::TimeoutError(_) => {
            FileStorageError::Unreachable(message)
        }
        _ => classify(e.code(), message),
    }
}

pub struct S3Storage {
    settings: S3Settings,
    credentials: Option<Credentials>,
    client: OnceCell<Client>,
}

fn status<E, R>(e: &SdkError<E, R>) -> Option<u16>
where
    R: std::borrow::Borrow<aws_sdk_s3::config::http::HttpResponse>,
{
    e.raw_response().map(|r| r.borrow().status().as_u16())
}

/// A conditional write lost against an object that exists by now.
fn map_write_error<E>(e: SdkError<E>, location: &str) -> FileStorageError
where
    E: ProvideErrorMetadata + std::error::Error + Send + Sync + 'static,
{
    match status(&e) {
        Some(412) => FileStorageError::AlreadyExists(location.to_owned()),
        Some(409) => FileStorageError::Other(format!(
            "another write to `{location}` is in progress; try again"
        )),
        _ if e.code() == Some("PreconditionFailed") => {
            FileStorageError::AlreadyExists(location.to_owned())
        }
        _ => map_sdk_error(e),
    }
}

impl S3Storage {
    async fn client(&self) -> Result<&Client, FileStorageError> {
        self.client
            .get_or_try_init(|| async {
                // TLS with rustls and the ring provider; certificates come from the platform.
                let http = aws_smithy_http_client::Builder::new()
                    .tls_provider(aws_smithy_http_client::tls::Provider::Rustls(
                        aws_smithy_http_client::tls::rustls_provider::CryptoMode::Ring,
                    ))
                    .build_https();
                let mut loader =
                    aws_config::defaults(aws_config::BehaviorVersion::latest()).http_client(http);
                if let Some(region) = &self.settings.region {
                    loader = loader.region(Region::new(region.clone()));
                }
                if let Some(profile) = &self.settings.profile {
                    loader = loader.profile_name(profile);
                }
                if let Some(credentials) = &self.credentials {
                    loader = loader.credentials_provider(credentials.clone());
                }
                let shared = loader.load().await;
                let mut builder = aws_sdk_s3::config::Builder::from(&shared)
                    .force_path_style(self.settings.force_path_style);
                if let Some(endpoint) = &self.settings.endpoint {
                    builder = builder.endpoint_url(endpoint);
                }
                if shared.region().is_none() {
                    // S3-compatible services rarely care; the SDK insists on one.
                    builder = builder.region(Region::new("us-east-1"));
                }
                Ok(Client::from_conf(builder.build()))
            })
            .await
    }
}

impl S3Storage {
    /// The object key of a path inside this storage, and how to show it.
    fn key(&self, path: &str) -> Result<(String, String), FileStorageError> {
        let path = file_segments(path)?.join("/");
        let key = object_key(&self.settings.prefix, &path);
        let location = format!("s3://{}/{key}", self.settings.bucket);
        Ok((key, location))
    }

    /// Whether an object exists. `None`: not allowed to know (without `s3:ListBucket`, AWS
    /// answers 403 instead of 404 for a missing object).
    async fn exists(&self, client: &Client, key: &str) -> Result<Option<bool>, FileStorageError> {
        match client
            .head_object()
            .bucket(&self.settings.bucket)
            .key(key)
            .send()
            .await
        {
            Ok(_) => Ok(Some(true)),
            Err(e) => {
                let missing = e
                    .as_service_error()
                    .is_some_and(aws_sdk_s3::operation::head_object::HeadObjectError::is_not_found)
                    || status(&e) == Some(404);
                if missing {
                    Ok(Some(false))
                } else if status(&e) == Some(403) && self.settings.endpoint.is_none() {
                    // AWS enforces the write's condition, so nothing can be overwritten.
                    Ok(None)
                } else {
                    Err(map_sdk_error(e))
                }
            }
        }
    }

    /// Names that are taken are refused before anything is sent.
    async fn refuse_existing(
        &self,
        client: &Client,
        key: &str,
        location: &str,
    ) -> Result<(), FileStorageError> {
        if self.exists(client, key).await? == Some(true) {
            return Err(FileStorageError::AlreadyExists(location.to_owned()));
        }
        Ok(())
    }
}

/// An object being written.
struct S3Writer {
    client: Client,
    bucket: String,
    key: String,
    location: String,
    encryption: Option<Encryption>,
    /// Set once the file outgrew a single request.
    upload_id: Option<String>,
    parts: Vec<CompletedPart>,
    /// The part being collected.
    buffer: Vec<u8>,
}

impl S3Writer {
    fn next_number(&self) -> i32 {
        i32::try_from(self.parts.len()).map_or(i32::MAX, |n| n.saturating_add(1))
    }

    async fn upload_part(&mut self) -> Result<(), FileStorageError> {
        let number = self.next_number();
        if number > MAX_PARTS {
            return Err(FileStorageError::Invalid(format!(
                "`{}` is too large for S3 (more than {MAX_PARTS} parts).",
                self.location
            )));
        }
        let upload_id = match &self.upload_id {
            Some(id) => id.clone(),
            None => {
                let mut request = self
                    .client
                    .create_multipart_upload()
                    .bucket(&self.bucket)
                    .key(&self.key);
                if let Some(e) = &self.encryption {
                    request = request
                        .server_side_encryption(e.algorithm.clone())
                        .set_ssekms_key_id(e.kms_key_id.clone());
                }
                let created = request.send().await.map_err(map_sdk_error)?;
                let id = created.upload_id().ok_or_else(|| {
                    FileStorageError::Other("S3 did not return an upload id".into())
                })?;
                self.upload_id = Some(id.to_owned());
                id.to_owned()
            }
        };
        let body = std::mem::take(&mut self.buffer);
        let done = self
            .client
            .upload_part()
            .bucket(&self.bucket)
            .key(&self.key)
            .upload_id(upload_id)
            .part_number(number)
            .body(ByteStream::from(body))
            .send()
            .await
            .map_err(map_sdk_error)?;
        self.parts.push(
            CompletedPart::builder()
                .part_number(number)
                .set_e_tag(done.e_tag().map(str::to_owned))
                .build(),
        );
        Ok(())
    }

    async fn put_whole(&mut self) -> Result<(), FileStorageError> {
        let mut request = self
            .client
            .put_object()
            .bucket(&self.bucket)
            .key(&self.key)
            .if_none_match("*")
            .body(ByteStream::from(std::mem::take(&mut self.buffer)));
        if let Some(e) = &self.encryption {
            request = request
                .server_side_encryption(e.algorithm.clone())
                .set_ssekms_key_id(e.kms_key_id.clone());
        }
        request
            .send()
            .await
            .map_err(|e| map_write_error(e, &self.location))?;
        Ok(())
    }

    async fn complete(&mut self) -> Result<(), FileStorageError> {
        if !self.buffer.is_empty() {
            self.upload_part().await?;
        }
        let upload_id = self.upload_id.clone().unwrap_or_default();
        // The completion is conditional; looking once more also covers a service that ignores
        // the condition, except for two writers finishing at the same moment.
        match self
            .client
            .head_object()
            .bucket(&self.bucket)
            .key(&self.key)
            .send()
            .await
        {
            Ok(_) => return Err(FileStorageError::AlreadyExists(self.location.clone())),
            Err(e) if matches!(status(&e), Some(403 | 404)) => {}
            Err(e) => return Err(map_sdk_error(e)),
        }
        self.client
            .complete_multipart_upload()
            .bucket(&self.bucket)
            .key(&self.key)
            .upload_id(upload_id)
            .if_none_match("*")
            .multipart_upload(
                CompletedMultipartUpload::builder()
                    .set_parts(Some(self.parts.clone()))
                    .build(),
            )
            .send()
            .await
            .map_err(|e| map_write_error(e, &self.location))?;
        self.upload_id = None;
        Ok(())
    }

    /// Removes the parts sent so far.
    async fn discard(&mut self) -> Result<(), FileStorageError> {
        let Some(upload_id) = self.upload_id.clone() else {
            return Ok(());
        };
        self.client
            .abort_multipart_upload()
            .bucket(&self.bucket)
            .key(&self.key)
            .upload_id(upload_id)
            .send()
            .await
            .map_err(map_sdk_error)?;
        self.upload_id = None;
        Ok(())
    }
}

impl Drop for S3Writer {
    fn drop(&mut self) {
        let Some(upload_id) = self.upload_id.take() else {
            return;
        };
        // Cannot wait here; without a runtime (the process is ending) the bucket's lifecycle
        // rule has to clean up.
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let request = self
            .client
            .abort_multipart_upload()
            .bucket(&self.bucket)
            .key(&self.key)
            .upload_id(upload_id);
        runtime.spawn(async move {
            let _ = request.send().await;
        });
    }
}

#[async_trait]
impl FileWriter for S3Writer {
    async fn write(&mut self, mut data: &[u8]) -> Result<(), FileStorageError> {
        while !data.is_empty() {
            let size = part_size(self.next_number());
            // A full part is sent only when more follows, so a file of exactly one part is
            // still a single request.
            if self.buffer.len() >= size {
                self.upload_part().await?;
                continue;
            }
            let take = data.len().min(size - self.buffer.len());
            self.buffer.extend_from_slice(&data[..take]);
            data = &data[take..];
        }
        Ok(())
    }

    async fn finish(mut self: Box<Self>) -> Result<String, FileStorageError> {
        let done = if self.upload_id.is_none() {
            self.put_whole().await
        } else {
            self.complete().await
        };
        match done {
            Ok(()) => Ok(self.location.clone()),
            Err(e) => {
                // Whatever is left is retried by `drop`.
                let _ = self.discard().await;
                Err(e)
            }
        }
    }

    async fn abort(mut self: Box<Self>) -> Result<(), FileStorageError> {
        self.discard().await
    }
}

struct S3Reader(ByteStream);

#[async_trait]
impl FileReader for S3Reader {
    async fn next_chunk(&mut self) -> Result<Option<Vec<u8>>, FileStorageError> {
        match self.0.try_next().await {
            Ok(chunk) => Ok(chunk.map(|c| c.to_vec())),
            Err(e) => Err(FileStorageError::Unreachable(e.to_string())),
        }
    }
}

#[async_trait]
impl FileStorage for S3Storage {
    fn kind(&self) -> &'static str {
        "s3"
    }

    fn describe(&self) -> String {
        let prefix = self.settings.prefix.trim_matches('/');
        if prefix.is_empty() {
            format!("s3://{}/", self.settings.bucket)
        } else {
            format!("s3://{}/{prefix}/", self.settings.bucket)
        }
    }

    async fn test(&self) -> Result<(), FileStorageError> {
        let client = self.client().await?;
        // Write and remove a small probe object: this checks the permissions that writes need.
        let key = object_key(
            &self.settings.prefix,
            &format!(".fathom-write-test-{}", std::process::id()),
        );
        let mut request = client
            .put_object()
            .bucket(&self.settings.bucket)
            .key(&key)
            .body(ByteStream::from_static(b"fathom"));
        if let Some(e) = &self.settings.encryption {
            request = request
                .server_side_encryption(e.algorithm.clone())
                .set_ssekms_key_id(e.kms_key_id.clone());
        }
        request.send().await.map_err(map_sdk_error)?;
        // Cleaning up may be denied for write-only credentials; the probe is a few bytes.
        let _ = client
            .delete_object()
            .bucket(&self.settings.bucket)
            .key(&key)
            .send()
            .await;
        Ok(())
    }

    async fn create(&self, path: &str) -> Result<Box<dyn FileWriter>, FileStorageError> {
        let (key, location) = self.key(path)?;
        let client = self.client().await?;
        self.refuse_existing(client, &key, &location).await?;
        Ok(Box::new(S3Writer {
            client: client.clone(),
            bucket: self.settings.bucket.clone(),
            key,
            location,
            encryption: self.settings.encryption.clone(),
            upload_id: None,
            parts: Vec::new(),
            buffer: Vec::new(),
        }))
    }

    async fn open(&self, path: &str) -> Result<Box<dyn FileReader>, FileStorageError> {
        let (key, _) = self.key(path)?;
        let client = self.client().await?;
        let object = client
            .get_object()
            .bucket(&self.settings.bucket)
            .key(&key)
            .send()
            .await
            .map_err(|e| {
                if e.code() == Some("NoSuchKey") {
                    FileStorageError::NotFound(path.to_owned())
                } else {
                    map_sdk_error(e)
                }
            })?;
        Ok(Box::new(S3Reader(object.body)))
    }

    async fn list(&self, folder: &str, limit: usize) -> Result<Listing, FileStorageError> {
        let folder = folder_segments(folder)?.join("/");
        let client = self.client().await?;
        let base = self.settings.prefix.trim_matches('/');
        let base = if base.is_empty() {
            String::new()
        } else {
            format!("{base}/")
        };
        let prefix = if folder.is_empty() {
            base.clone()
        } else {
            format!("{base}{folder}/")
        };
        let mut listing = Listing::default();
        let mut pages = client
            .list_objects_v2()
            .bucket(&self.settings.bucket)
            .prefix(prefix)
            .into_paginator()
            .send();
        while let Some(page) = pages.next().await {
            for object in page.map_err(map_sdk_error)?.contents() {
                let Some(path) = object.key().and_then(|k| k.strip_prefix(&base)) else {
                    continue;
                };
                // Folder markers, and keys that no path could name.
                if path.ends_with('/')
                    || file_segments(path).map(|s| s.join("/")) != Ok(path.into())
                {
                    continue;
                }
                if listing.files.len() == limit {
                    listing.truncated = true;
                    listing.files.sort_by(|a, b| a.path.cmp(&b.path));
                    return Ok(listing);
                }
                listing.files.push(StoredFile {
                    path: path.to_owned(),
                    size: u64::try_from(object.size().unwrap_or(0)).unwrap_or(0),
                    modified: object
                        .last_modified()
                        .and_then(|t| std::time::SystemTime::try_from(*t).ok()),
                });
            }
        }
        listing.files.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(listing)
    }

    async fn delete(&self, path: &str) -> Result<(), FileStorageError> {
        let (key, _) = self.key(path)?;
        let client = self.client().await?;
        // Deleting a missing object succeeds on S3; say that it was not there.
        if self.exists(client, &key).await? == Some(false) {
            return Err(FileStorageError::NotFound(path.to_owned()));
        }
        client
            .delete_object()
            .bucket(&self.settings.bucket)
            .key(&key)
            .send()
            .await
            .map_err(map_sdk_error)?;
        Ok(())
    }
}

pub struct S3Factory;

impl FileStorageFactory for S3Factory {
    fn kind(&self) -> &'static str {
        "s3"
    }

    fn create(&self, config: &FileStorageConfig) -> Result<Arc<dyn FileStorage>, FileStorageError> {
        let settings = parse_settings(config)?;
        let secret = |key: &str| {
            config
                .secrets
                .get(key)
                .map(|s| s.expose_secret().to_owned())
        };
        let credentials = match (secret("access_key_id"), secret("secret_access_key")) {
            (Some(id), Some(key)) => Some(Credentials::new(
                id,
                key,
                secret("session_token"),
                None,
                "fathom-config",
            )),
            (None, None) => None,
            _ => {
                return Err(FileStorageError::Invalid(format!(
                    "`{}`: set both `access_key_id` and `secret_access_key`, or neither to use the AWS credential chain.",
                    config.name
                )));
            }
        };
        Ok(Arc::new(S3Storage {
            settings,
            credentials,
            client: OnceCell::new(),
        }))
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use secrecy::SecretString;

    use super::*;

    fn config(settings: &[(&str, &str)], secrets: &[(&str, &str)]) -> FileStorageConfig {
        FileStorageConfig {
            name: "Analytics archive".into(),
            kind: "s3".into(),
            settings: settings
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect(),
            secrets: secrets
                .iter()
                .map(|(k, v)| ((*k).to_owned(), SecretString::from((*v).to_owned())))
                .collect::<BTreeMap<_, _>>(),
        }
    }

    #[test]
    fn a_bucket_is_required_and_must_be_just_a_name() {
        assert!(parse_settings(&config(&[], &[])).is_err());
        for bad in ["s3://b", "a/b", "my bucket"] {
            assert!(
                parse_settings(&config(&[("bucket", bad)], &[])).is_err(),
                "{bad}"
            );
        }
        let s =
            parse_settings(&config(&[("bucket", "acme"), ("prefix", "exports/")], &[])).unwrap();
        assert_eq!(s.bucket, "acme");
        assert_eq!(s.prefix, "exports/");
        assert!(!s.force_path_style, "virtual-hosted style against AWS");
    }

    #[test]
    fn a_custom_endpoint_switches_to_path_style_unless_told_otherwise() {
        let s = parse_settings(&config(
            &[("bucket", "b"), ("endpoint", "http://localhost:9000")],
            &[],
        ))
        .unwrap();
        assert!(s.force_path_style);
        let s = parse_settings(&config(
            &[
                ("bucket", "b"),
                ("endpoint", "https://s3.example.com"),
                ("force_path_style", "false"),
            ],
            &[],
        ))
        .unwrap();
        assert!(!s.force_path_style);
        assert!(
            parse_settings(&config(
                &[("bucket", "b"), ("endpoint", "localhost:9000")],
                &[]
            ))
            .is_err()
        );
        assert!(
            parse_settings(&config(
                &[("bucket", "b"), ("force_path_style", "maybe")],
                &[]
            ))
            .is_err()
        );
    }

    #[test]
    fn keys_join_prefix_and_path_with_one_slash() {
        assert_eq!(object_key("", "a/b.csv"), "a/b.csv");
        assert_eq!(object_key("exports", "a.csv"), "exports/a.csv");
        assert_eq!(object_key("/exports/", "a.csv"), "exports/a.csv");
    }

    #[test]
    fn paths_that_leave_the_prefix_are_refused() {
        let storage = S3Storage {
            settings: parse_settings(&config(&[("bucket", "b"), ("prefix", "p")], &[])).unwrap(),
            credentials: None,
            client: OnceCell::new(),
        };
        for bad in ["", "/a", "../a", "a/../b", "a\0"] {
            assert!(storage.key(bad).is_err(), "{bad:?}");
        }
        assert_eq!(
            storage.key("a//b.csv").unwrap(),
            ("p/a/b.csv".into(), "s3://b/p/a/b.csv".into())
        );
    }

    #[test]
    fn parts_start_small_and_grow_so_that_huge_files_fit_the_part_limit() {
        assert_eq!(part_size(1), 8 * MIB);
        assert_eq!(part_size(1000), 8 * MIB);
        assert_eq!(part_size(1001), 16 * MIB);
        assert_eq!(part_size(MAX_PARTS), LARGEST_PART);
        let total = |parts: i32| (1..=parts).map(|n| part_size(n) as u64).sum::<u64>();
        assert!(total(MAX_PARTS) > 3 << 40, "more than 3 TiB fit");
        // About 120 GiB need no more than 64 MiB of buffer.
        assert!(total(4000) > 100 << 30);
        assert_eq!(part_size(4000), 64 * MIB);
    }

    #[test]
    fn encryption_settings_are_checked() {
        let parse = |extra: &[(&str, &str)]| {
            let mut settings = vec![("bucket", "b")];
            settings.extend_from_slice(extra);
            parse_settings(&config(&settings, &[])).map(|s| s.encryption)
        };
        assert_eq!(parse(&[]).unwrap(), None);
        assert_eq!(parse(&[("sse", "none")]).unwrap(), None);
        assert_eq!(
            parse(&[("sse", "AES256")]).unwrap().map(|e| e.algorithm),
            Some(ServerSideEncryption::Aes256)
        );
        let kms = parse(&[("sse", "aws:kms"), ("sse_kms_key_id", "key-1")])
            .unwrap()
            .unwrap();
        assert_eq!(kms.algorithm, ServerSideEncryption::AwsKms);
        assert_eq!(kms.kms_key_id.as_deref(), Some("key-1"));
        assert!(parse(&[("sse", "aws:kms")]).unwrap().is_some());
        for bad in [
            &[("sse", "aes")][..],
            &[("sse_kms_key_id", "key-1")],
            &[("sse", "AES256"), ("sse_kms_key_id", "key-1")],
        ] {
            assert!(parse(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn s3_error_codes_are_classified() {
        assert!(matches!(
            classify(Some("AccessDenied"), "m".into()),
            FileStorageError::Denied(_)
        ));
        assert!(matches!(
            classify(Some("InvalidAccessKeyId"), "m".into()),
            FileStorageError::Denied(_)
        ));
        assert!(matches!(
            classify(Some("NoSuchBucket"), "m".into()),
            FileStorageError::Invalid(_)
        ));
        assert!(matches!(
            classify(Some("SlowDown"), "m".into()),
            FileStorageError::Other(_)
        ));
        assert!(matches!(
            classify(None, "m".into()),
            FileStorageError::Other(_)
        ));
    }

    #[test]
    fn credentials_come_in_pairs_or_not_at_all() {
        let base = [("bucket", "b")];
        assert!(
            S3Factory.create(&config(&base, &[])).is_ok(),
            "falls back to the AWS chain"
        );
        assert!(
            S3Factory
                .create(&config(
                    &base,
                    &[("access_key_id", "AKIA"), ("secret_access_key", "s")]
                ))
                .is_ok()
        );
        let lone = S3Factory
            .create(&config(&base, &[("access_key_id", "AKIA")]))
            .err()
            .unwrap();
        assert!(lone.to_string().contains("both"), "{lone}");
    }

    #[test]
    fn describe_shows_the_bucket_and_prefix_but_no_secrets() {
        let d = S3Factory
            .create(&config(
                &[("bucket", "acme-analytics"), ("prefix", "/exports/")],
                &[
                    ("access_key_id", "AKIASECRET"),
                    ("secret_access_key", "topsecret"),
                ],
            ))
            .unwrap();
        assert_eq!(d.describe(), "s3://acme-analytics/exports/");
        assert!(
            !format!("{:?}", config(&[], &[("secret_access_key", "topsecret")]))
                .contains("topsecret")
        );
    }
}
