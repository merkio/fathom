//! Running another program (a dump or restore tool) without a shell.

use std::collections::BTreeMap;

use async_trait::async_trait;
use secrecy::SecretString;
use thiserror::Error;

use crate::backup::{BackupError, ByteSink, ByteSource, Cancellation};

/// A program and the arguments that always go first: `["pg_dump"]` or
/// `["podman", "run", "--rm", "-i", "postgres:18", "pg_dump"]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolCommand {
    pub program: String,
    pub args: Vec<String>,
}

impl ToolCommand {
    pub fn new(program: impl Into<String>) -> Self {
        Self {
            program: program.into(),
            args: Vec::new(),
        }
    }

    /// From a program and its leading arguments; `None` when there is no program.
    pub fn from_words(mut words: Vec<String>) -> Option<Self> {
        if words.first().is_none_or(|p| p.trim().is_empty()) {
            return None;
        }
        let program = words.remove(0);
        Some(Self {
            program,
            args: words,
        })
    }
}

/// The tools the user configured (in `fathom.toml` only: a tool is a program that runs),
/// by their key under `[backup.tools]`. Anything not configured is looked up on `PATH`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Tools(pub BTreeMap<String, ToolCommand>);

impl Tools {
    /// What runs for `key`: the configured command, else `program` from `PATH`.
    pub fn command(&self, key: &str, program: &str) -> ToolCommand {
        self.0
            .get(key)
            .cloned()
            .unwrap_or_else(|| ToolCommand::new(program))
    }

    pub fn is_configured(&self, name: &str) -> bool {
        self.0.contains_key(name)
    }
}

/// One run of a tool.
pub struct ToolInvocation {
    pub command: ToolCommand,
    /// After the command's own arguments. Never a secret.
    pub args: Vec<String>,
    /// Set in the program's environment; scrubbed from anything it prints.
    pub secrets: Vec<(String, SecretString)>,
    /// Also set in its environment; not secret.
    pub env: Vec<(String, String)>,
    /// Variables it must not inherit.
    pub unset: Vec<String>,
}

impl ToolInvocation {
    pub fn new(command: ToolCommand, args: Vec<String>) -> Self {
        Self {
            command,
            args,
            secrets: Vec::new(),
            env: Vec::new(),
            unset: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ToolError {
    /// The program could not be started.
    #[error("`{program}` was not found or cannot be run: {message}")]
    NotFound { program: String, message: String },
    /// Configured or found, but not usable for this.
    #[error("{0}")]
    Unsuitable(String),
    /// It ran and failed; `output` is the end of what it printed, secrets removed.
    #[error("`{program}` failed: {output}")]
    Failed { program: String, output: String },
}

#[async_trait]
pub trait ToolRunner: Send + Sync {
    /// Runs to the end and returns what it printed. For short questions (`--version`).
    async fn output(&self, invocation: ToolInvocation) -> Result<String, BackupError>;

    /// Runs with `input` as its standard input and its standard output written to `output`, in
    /// pieces. When `input`, `output` or `cancel` stops it, the program is ended before its
    /// input is closed, so that a truncated input is never taken for the whole.
    async fn run(
        &self,
        invocation: ToolInvocation,
        input: Option<&mut dyn ByteSource>,
        output: Option<&mut dyn ByteSink>,
        cancel: &dyn Cancellation,
    ) -> Result<(), BackupError>;
}
