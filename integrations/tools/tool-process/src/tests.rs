#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use ports::ToolCommand;
use secrecy::SecretString;

use super::*;

#[derive(Default)]
struct Flag(AtomicBool, tokio::sync::Notify);

#[async_trait]
impl Cancellation for Flag {
    fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
    async fn cancelled(&self) {
        while !self.is_cancelled() {
            self.1.notified().await;
        }
    }
}

struct Chunks(Vec<Result<Vec<u8>, BackupError>>);

#[async_trait]
impl ByteSource for Chunks {
    async fn next_chunk(&mut self) -> Result<Option<Vec<u8>>, BackupError> {
        if self.0.is_empty() {
            return Ok(None);
        }
        self.0.remove(0).map(Some)
    }
}

#[derive(Default)]
struct Collected(Vec<u8>);

#[async_trait]
impl ByteSink for Collected {
    async fn write(&mut self, data: &[u8]) -> Result<(), BackupError> {
        self.0.extend_from_slice(data);
        Ok(())
    }
}

/// `sh` stands in for a tool; the script is a test's own.
fn sh(script: &str) -> ToolInvocation {
    ToolInvocation::new(ToolCommand::new("sh"), vec!["-c".into(), script.into()])
}

#[tokio::test]
async fn input_is_piped_through_to_output() {
    let data: Vec<u8> = (0..3_000_000u32).map(|i| (i % 251) as u8).collect();
    let mut input = Chunks(data.chunks(100_000).map(|c| Ok(c.to_vec())).collect());
    let mut output = Collected::default();
    ProcessRunner
        .run(
            sh("cat"),
            Some(&mut input),
            Some(&mut output),
            &Flag::default(),
        )
        .await
        .unwrap();
    assert!(output.0 == data);
}

#[tokio::test]
async fn secrets_reach_the_environment_and_are_scrubbed_from_errors() {
    let mut invocation = sh("echo \"bad password $SECRET\" >&2; exit 3");
    invocation.secrets = vec![("SECRET".into(), SecretString::from("hunter2"))];
    let err = ProcessRunner
        .run(invocation, None, None, &Flag::default())
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("bad password [redacted]"), "{err}");
    assert!(!err.contains("hunter2"));

    let mut invocation = sh("printf %s \"$SECRET\"");
    invocation.secrets = vec![("SECRET".into(), SecretString::from("hunter2"))];
    assert_eq!(
        ProcessRunner.output(invocation).await.unwrap(),
        "[redacted]"
    );
}

#[tokio::test]
async fn a_missing_program_is_said_to_be_missing() {
    let invocation = ToolInvocation::new(ToolCommand::new("fathom-no-such-tool"), Vec::new());
    let err = ProcessRunner.output(invocation).await.unwrap_err();
    assert!(
        matches!(err, BackupError::Tool(ToolError::NotFound { .. })),
        "{err:?}"
    );
}

#[tokio::test]
async fn a_failing_source_ends_the_tool_before_its_input_ends() {
    // The script writes the marker only if it sees the end of its input.
    let dir = std::env::temp_dir().join(format!("fathom-tool-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let marker = dir.join("saw-the-end");
    let script = format!("cat >/dev/null; touch '{}'", marker.display());
    let mut input = Chunks(vec![
        Ok(b"half".to_vec()),
        Err(BackupError::Corrupt("broken".into())),
    ]);
    let err = ProcessRunner
        .run(sh(&script), Some(&mut input), None, &Flag::default())
        .await
        .unwrap_err();
    assert_eq!(err, BackupError::Corrupt("broken".into()));
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(!marker.exists(), "the tool saw its input end");
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn cancel_stops_a_running_tool_promptly() {
    let flag = std::sync::Arc::new(Flag::default());
    let cancel = flag.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(200)).await;
        cancel.0.store(true, Ordering::SeqCst);
        cancel.1.notify_waiters();
    });
    let started = Instant::now();
    let mut output = Collected::default();
    let err = ProcessRunner
        .run(sh("exec sleep 60"), None, Some(&mut output), flag.as_ref())
        .await
        .unwrap_err();
    assert_eq!(err, BackupError::Cancelled);
    assert!(started.elapsed() < Duration::from_secs(20));
}

#[tokio::test]
async fn arguments_are_never_interpreted_by_a_shell() {
    let invocation = ToolInvocation::new(
        ToolCommand::new("printf"),
        vec!["%s".into(), "$(echo no) `echo no` ; rm".into()],
    );
    assert_eq!(
        ProcessRunner.output(invocation).await.unwrap(),
        "$(echo no) `echo no` ; rm"
    );
}

#[tokio::test]
async fn the_tool_gets_the_variables_it_is_given_and_not_those_taken_away() {
    let mut invocation = sh("printf '%s|%s' \"$PGSSLCERT\" \"${HOME-unset}\"");
    invocation
        .env
        .push(("PGSSLCERT".into(), "/dev/null/none".into()));
    invocation.unset.push("HOME".into());
    let output = ProcessRunner::new()
        .output(invocation)
        .await
        .expect("output");
    assert_eq!(output.trim(), "/dev/null/none|unset");
}
