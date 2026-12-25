//! Implements `ToolRunner` with child processes: no shell, secrets only in the environment,
//! output in pieces, and nothing left running.

use std::process::Stdio;
use std::time::Duration;

use async_trait::async_trait;
use ports::{
    BackupError, ByteSink, ByteSource, Cancellation, ToolError, ToolInvocation, ToolRunner,
};
use secrecy::ExposeSecret;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::process::{Child, ChildStdin, Command};

/// How long a tool has to end after being asked, before it is killed.
const GRACE: Duration = Duration::from_secs(5);
/// A version question that takes longer is stuck (an image being pulled gets this long too).
const QUESTION_TIMEOUT: Duration = Duration::from_secs(300);
/// How much of what a tool printed on stderr is kept for the error message.
const TAIL: usize = 4000;
const PIECE: usize = 64 * 1024;

#[derive(Debug, Default, Clone, Copy)]
pub struct ProcessRunner;

impl ProcessRunner {
    pub fn new() -> Self {
        Self
    }
}

fn command(invocation: &ToolInvocation) -> Command {
    let mut command = Command::new(&invocation.command.program);
    command
        .args(&invocation.command.args)
        .args(&invocation.args)
        .kill_on_drop(true);
    for name in &invocation.unset {
        command.env_remove(name);
    }
    command.envs(invocation.env.iter().map(|(k, v)| (k, v)));
    for (name, value) in &invocation.secrets {
        command.env(name, value.expose_secret());
    }
    command
}

fn not_found(program: &str, e: std::io::Error) -> BackupError {
    ToolError::NotFound {
        program: program.to_owned(),
        message: e.to_string(),
    }
    .into()
}

/// What the tool printed, without any secret it was given.
fn scrub(invocation: &ToolInvocation, output: &[u8]) -> String {
    let mut text = String::from_utf8_lossy(output).trim().to_owned();
    for (_, value) in &invocation.secrets {
        let value = value.expose_secret();
        if !value.is_empty() {
            text = text.replace(value, "[redacted]");
        }
    }
    text
}

fn failed(
    invocation: &ToolInvocation,
    status: std::process::ExitStatus,
    output: &[u8],
) -> BackupError {
    let mut text = scrub(invocation, output);
    if text.is_empty() {
        text = status.to_string();
    }
    ToolError::Failed {
        program: invocation.command.program.clone(),
        output: text,
    }
    .into()
}

/// The last `TAIL` bytes of a stream.
async fn tail(mut from: impl AsyncRead + Unpin) -> Vec<u8> {
    let mut kept = Vec::new();
    let mut buffer = vec![0; 4096];
    loop {
        match from.read(&mut buffer).await {
            Ok(0) | Err(_) => return kept,
            Ok(n) => {
                kept.extend_from_slice(&buffer[..n]);
                if kept.len() > TAIL {
                    kept.drain(..kept.len() - TAIL);
                }
            }
        }
    }
}

/// Ends a tool that is still running.
async fn stop(child: &mut Child) {
    #[cfg(unix)]
    {
        use rustix::process::{Pid, Signal, kill_process};
        let pid = child
            .id()
            .and_then(|id| i32::try_from(id).ok())
            .and_then(Pid::from_raw);
        if let Some(pid) = pid
            && kill_process(pid, Signal::TERM).is_ok()
            && tokio::time::timeout(GRACE, child.wait()).await.is_ok()
        {
            return;
        }
    }
    let _ = child.kill().await;
}

/// Feeds the tool its input. `Err` is a failure of the source; a tool that stops reading is not
/// one (its exit status says why). The pipe is returned unclosed on failure.
async fn feed(
    input: Option<&mut dyn ByteSource>,
    stdin: &mut Option<ChildStdin>,
) -> Result<(), BackupError> {
    let (Some(input), Some(pipe)) = (input, stdin.as_mut()) else {
        return Ok(());
    };
    while let Some(chunk) = input.next_chunk().await? {
        if pipe.write_all(&chunk).await.is_err() {
            break;
        }
    }
    let _ = pipe.shutdown().await;
    // Closing is the tool's end of input, and only happens once the source ended well.
    *stdin = None;
    Ok(())
}

async fn drain(
    stdout: Option<tokio::process::ChildStdout>,
    output: Option<&mut dyn ByteSink>,
) -> Result<(), BackupError> {
    let (Some(mut stdout), Some(output)) = (stdout, output) else {
        return Ok(());
    };
    let mut buffer = vec![0; PIECE];
    loop {
        let n = stdout
            .read(&mut buffer)
            .await
            .map_err(|e| BackupError::Io(format!("could not read from the tool: {e}")))?;
        if n == 0 {
            return Ok(());
        }
        output.write(&buffer[..n]).await?;
    }
}

#[async_trait]
impl ToolRunner for ProcessRunner {
    async fn output(&self, invocation: ToolInvocation) -> Result<String, BackupError> {
        let program = invocation.command.program.clone();
        let run = command(&invocation).stdin(Stdio::null()).output();
        let out = tokio::time::timeout(QUESTION_TIMEOUT, run)
            .await
            .map_err(|_| {
                BackupError::from(ToolError::Unsuitable(format!(
                    "`{program}` did not answer in time."
                )))
            })?
            .map_err(|e| not_found(&program, e))?;
        if !out.status.success() {
            return Err(failed(&invocation, out.status, &out.stderr));
        }
        Ok(scrub(&invocation, &out.stdout))
    }

    async fn run(
        &self,
        invocation: ToolInvocation,
        input: Option<&mut dyn ByteSource>,
        output: Option<&mut dyn ByteSink>,
        cancel: &dyn Cancellation,
    ) -> Result<(), BackupError> {
        if cancel.is_cancelled() {
            return Err(BackupError::Cancelled);
        }
        let program = invocation.command.program.clone();
        let mut command = command(&invocation);
        command
            .stdin(if input.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(if output.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stderr(Stdio::piped());
        let mut child = command.spawn().map_err(|e| not_found(&program, e))?;
        // Held here, not by the feeding future, so that stopping never closes it first.
        let mut stdin = child.stdin.take();
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();

        let errors = async {
            Ok::<_, BackupError>(match stderr {
                Some(pipe) => tail(pipe).await,
                None => Vec::new(),
            })
        };
        // A failure of the source or the sink ends the wait at once; the tool is then stopped.
        let work = async {
            let data = async {
                tokio::try_join!(feed(input, &mut stdin), drain(stdout, output)).map(|_| ())
            };
            tokio::try_join!(data, errors).map(|((), errors)| errors)
        };
        let done = tokio::select! {
            done = work => done,
            () = cancel.cancelled() => Err(BackupError::Cancelled),
        };
        match done {
            Ok(errors) => {
                let status = tokio::select! {
                    status = child.wait() => status,
                    () = cancel.cancelled() => {
                        stop(&mut child).await;
                        return Err(BackupError::Cancelled);
                    }
                };
                let status = status.map_err(|e| BackupError::Io(e.to_string()))?;
                if status.success() {
                    Ok(())
                } else {
                    Err(failed(&invocation, status, &errors))
                }
            }
            Err(e) => {
                stop(&mut child).await;
                drop(stdin);
                Err(e)
            }
        }
    }
}

#[cfg(all(test, unix))]
mod tests;
