//! The wire protocol between a front end and a remote backend.
//!
//! The messages themselves are `client_core::Command` and `client_core::Event`; this crate adds
//! what a connection needs around them: a handshake (version and access token), the data a front
//! end needs before it can draw anything (database dialects, LLM providers), and a JSON codec.
//!
//! Secrets cross the wire in one direction only: a password or API key the user typed travels
//! inside a `Command` to the backend that stores it. Events never contain one. The connection
//! must be local or protected by the transport (TLS, an SSH tunnel); the server binds to
//! localhost by default.

use application::secret_wire;
use application::usecases::HostInfo;
use client_core::{Command, Event, Keymap};
use domain::ProviderId;
use secrecy::SecretString;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
pub use sql_tools::{DialectInfo, FunctionInfo};

/// Bumped on any incompatible change to a message. Client and server must match exactly.
pub const VERSION: u32 = 8;

/// What the front end sends.
#[derive(Debug, Serialize, Deserialize)]
pub enum ClientFrame {
    /// First frame of a connection.
    Hello {
        version: u32,
        #[serde(with = "secret_wire::one")]
        token: SecretString,
    },
    Command(Box<Command>),
}

/// What the backend sends.
#[derive(Debug, Serialize, Deserialize)]
pub enum ServerFrame {
    /// Answer to an accepted `Hello`.
    Welcome(Welcome),
    /// The connection is refused (wrong version or token); the server then closes it.
    Rejected {
        reason: String,
    },
    Event(Box<Event>),
    /// A piece of a frame too large to send in one go. Join the `part`s up to the one marked
    /// `last` and decode that as a frame. Only one frame is in pieces at a time; other whole
    /// frames (progress, streaming text) may arrive in between.
    Chunk {
        part: String,
        last: bool,
    },
}

/// Frames longer than this (in bytes) are sent in pieces of about this size, so that a large
/// result does not hold up everything behind it.
pub const CHUNK_BYTES: usize = 256 * 1024;

/// The most a frame in pieces may add up to.
const MAX_JOINED_BYTES: usize = 1024 * 1024 * 1024;

/// Whether an event may arrive before a large one that was sent earlier: it changes nothing a
/// later frame depends on.
pub fn may_overtake(event: &Event) -> bool {
    matches!(
        event,
        Event::ExportProgress { .. }
            | Event::JobProgress { .. }
            | Event::AiText { .. }
            | Event::InlineText { .. }
    )
}

/// The text of an event's frame, as one message or as [`ServerFrame::Chunk`] messages.
pub fn encode_event(event: Event) -> Result<Vec<String>, CodecError> {
    let text = encode(&ServerFrame::Event(Box::new(event)))?;
    if text.len() <= CHUNK_BYTES {
        return Ok(vec![text]);
    }
    let mut pieces = Vec::new();
    let mut rest = text.as_str();
    while !rest.is_empty() {
        let mut end = rest.len().min(CHUNK_BYTES);
        while !rest.is_char_boundary(end) {
            end -= 1;
        }
        let (part, after) = rest.split_at(end);
        rest = after;
        pieces.push(encode(&ServerFrame::Chunk {
            part: part.to_owned(),
            last: rest.is_empty(),
        })?);
    }
    Ok(pieces)
}

/// Joins the pieces on the receiving side.
#[derive(Debug, Default)]
pub struct Joiner(String);

impl Joiner {
    /// The next frame, or `None` while it is still in pieces.
    pub fn push(&mut self, text: &str) -> Result<Option<ServerFrame>, CodecError> {
        match decode(text)? {
            ServerFrame::Chunk { part, last } => {
                if self.0.len() + part.len() > MAX_JOINED_BYTES {
                    self.0 = String::new();
                    return Err(CodecError::Malformed("a frame is too large".into()));
                }
                self.0.push_str(&part);
                if !last {
                    return Ok(None);
                }
                match decode(&std::mem::take(&mut self.0))? {
                    ServerFrame::Chunk { .. } => {
                        Err(CodecError::Malformed("a piece inside a piece".into()))
                    }
                    frame => Ok(Some(frame)),
                }
            }
            frame => Ok(Some(frame)),
        }
    }
}

/// What a front end needs to construct its presenter.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Welcome {
    pub version: u32,
    pub dialects: Vec<DialectInfo>,
    /// Each LLM provider, and whether it needs an API key.
    pub llm_providers: Vec<(ProviderId, bool)>,
    /// What the server allows, so that a front end offers only what works.
    pub host: HostInfo,
    /// The keyboard shortcuts of the server's `fathom.toml`.
    pub keys: ServerKeys,
}

/// A key with its modifiers, by the names `[keys]` uses. `command` is Control, or Command on
/// macOS.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyCombo {
    pub command: bool,
    pub alt: bool,
    pub shift: bool,
    pub key: String,
}

/// An action whose shortcuts the server's `[keys]` replaced (none: it has no shortcut).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyOverride {
    /// The action's name in `fathom.toml`, such as `run_query`.
    pub action: String,
    pub shortcuts: Vec<KeyCombo>,
}

/// What a front end applies over its own default shortcuts.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerKeys {
    pub overrides: Vec<KeyOverride>,
    /// What was wrong with `[keys]`.
    pub problems: Vec<String>,
}

impl From<&Keymap> for ServerKeys {
    fn from(keymap: &Keymap) -> Self {
        Self {
            overrides: keymap
                .overrides()
                .map(|(action, shortcuts)| KeyOverride {
                    action: action.id().to_owned(),
                    shortcuts: shortcuts
                        .iter()
                        .map(|s| KeyCombo {
                            command: s.command,
                            alt: s.alt,
                            shift: s.shift,
                            key: s.key.name().to_owned(),
                        })
                        .collect(),
                })
                .collect(),
            problems: keymap.problems().to_vec(),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum CodecError {
    #[error("malformed message: {0}")]
    Malformed(String),
}

/// One frame as a JSON text message.
pub fn encode<T: Serialize>(frame: &T) -> Result<String, CodecError> {
    serde_json::to_string(frame).map_err(|e| CodecError::Malformed(e.to_string()))
}

pub fn decode<T: DeserializeOwned>(text: &str) -> Result<T, CodecError> {
    serde_json::from_str(text).map_err(|e| CodecError::Malformed(e.to_string()))
}

/// Largest WebSocket message either side accepts. The server sends larger frames in pieces (see
/// [`ServerFrame::Chunk`]); this bounds a misbehaving peer, not normal use.
pub const MAX_FRAME_BYTES: usize = 64 * 1024 * 1024;

#[cfg(test)]
mod tests {
    use client_core::{SessionId, TabId};
    use domain::{Dialect, DriverKind, Function};
    use secrecy::ExposeSecret;

    use super::*;

    #[test]
    fn a_command_with_a_password_round_trips_and_stays_redacted_in_debug() {
        let profile = domain::ConnectionProfile::new("db", DriverKind::new("postgres"), "h");
        let frame = ClientFrame::Command(Box::new(Command::SaveConnection {
            profile,
            password: Some(SecretString::from("hunter2")),
        }));
        assert!(!format!("{frame:?}").contains("hunter2"));
        let text = encode(&frame).expect("encode");
        let ClientFrame::Command(command) = decode(&text).expect("decode") else {
            panic!("wrong frame");
        };
        let Command::SaveConnection { password, .. } = *command else {
            panic!("wrong command");
        };
        assert_eq!(password.expect("password").expose_secret(), "hunter2");
    }

    #[test]
    fn a_dialect_crosses_the_wire_with_its_signatures() {
        const FUNCTIONS: &[Function] = &[Function::new("F", &["a", "[b]"], "int")];
        let dialect = Dialect {
            name: "signed",
            functions: FUNCTIONS,
            ..Dialect::ANSI
        };
        let info = DialectInfo::new(DriverKind::new("x"), &dialect);
        let decoded: DialectInfo = decode(&encode(&info).expect("encode")).expect("decode");
        assert_eq!(decoded.into_dialect().1, dialect);
    }

    #[test]
    fn preferences_without_the_editor_settings_read_as_on() {
        let old = r#"{"theme":"Dark","explorer":true,"results":true,"side_panel":false}"#;
        let prefs: application::usecases::UiPrefs = decode(old).expect("decode");
        assert!(prefs.table_aliases && prefs.diagnostics);
    }

    #[test]
    fn plain_commands_and_events_round_trip() {
        let text = encode(&ClientFrame::Command(Box::new(Command::Execute {
            tab: TabId(3),
            session: SessionId(4),
            connection: domain::ConnectionId::new(),
            text: "select 1".into(),
        })))
        .expect("encode");
        let Ok(ClientFrame::Command(command)) = decode::<ClientFrame>(&text) else {
            panic!("wrong frame");
        };
        assert!(matches!(*command, Command::Execute { ref text, .. } if text == "select 1"));

        let text = encode(&ServerFrame::Event(Box::new(Event::Disconnected(
            SessionId(9),
        ))))
        .expect("encode");
        let Ok(ServerFrame::Event(event)) = decode::<ServerFrame>(&text) else {
            panic!("wrong frame");
        };
        assert!(matches!(*event, Event::Disconnected(SessionId(9))));
    }

    #[test]
    fn export_jobs_and_scripts_cross_the_wire() {
        let text = encode(&ClientFrame::Command(Box::new(Command::StartExport {
            job: client_core::JobId(7),
            session: SessionId(1),
            tab: Some(TabId(2)),
            confirmed: true,
            connection: domain::ConnectionId::new(),
            database: Some("shop".into()),
            source: client_core::ExportSource::Table {
                schema: "public".into(),
                table: "orders".into(),
            },
            destination: "Archive".into(),
            folder: "dump".into(),
            name: "orders.csv".into(),
            format: application::export::ExportFormat::Csv,
            table: None,
        })))
        .expect("encode");
        let Ok(ClientFrame::Command(command)) = decode::<ClientFrame>(&text) else {
            panic!("wrong frame");
        };
        assert!(matches!(
            *command,
            Command::StartExport { job, ref database, .. }
                if job.0 == 7 && database.as_deref() == Some("shop")
        ));

        let listing = application::ports::Listing {
            files: vec![application::ports::StoredFile {
                path: "a.sql".into(),
                size: 3,
                modified: Some(std::time::SystemTime::UNIX_EPOCH),
            }],
            truncated: true,
        };
        for event in [
            Event::Scripts {
                destination: "Archive".into(),
                result: Ok(listing),
            },
            Event::ExportFinished {
                job: client_core::JobId(7),
                outcome: client_core::ExportOutcome::Cancelled,
            },
        ] {
            let text = encode(&ServerFrame::Event(Box::new(event))).expect("encode");
            assert!(decode::<ServerFrame>(&text).is_ok(), "{text}");
        }
    }

    #[test]
    fn events_never_carry_secrets_by_construction() {
        // The only serde adapters for secrets are applied to Command fields (see secret_wire).
        let text = encode(&ServerFrame::Event(Box::new(Event::ApiKeyStatus {
            provider: ProviderId::new("openai"),
            set: Some(true),
        })))
        .expect("encode");
        assert!(text.contains("\"set\":true"));
    }

    #[test]
    fn dialects_cross_the_wire_and_are_shared_afterwards() {
        let info = DialectInfo::new(DriverKind::new("postgres"), &Dialect::ANSI);
        let welcome = Welcome {
            version: VERSION,
            dialects: vec![info.clone()],
            llm_providers: vec![(ProviderId::new("ollama"), false)],
            host: HostInfo::default(),
            keys: ServerKeys::default(),
        };
        let back: Welcome = decode(&encode(&welcome).expect("encode")).expect("decode");
        assert_eq!(back, welcome);

        let (kind, first) = back.dialects[0].clone().into_dialect();
        assert_eq!(kind, DriverKind::new("postgres"));
        assert_eq!(first, Dialect::ANSI);
        let (_, second) = info.into_dialect();
        // Same leaked data: nothing grows on a second connection.
        assert!(std::ptr::eq(first.name, second.name));
    }

    #[test]
    fn garbage_is_a_codec_error_not_a_panic() {
        assert!(decode::<ClientFrame>("{\"nope\":1}").is_err());
        assert!(decode::<ClientFrame>("").is_err());
    }

    #[test]
    fn backup_and_restore_messages_round_trip() {
        use client_core::{BackupOutcome, Command, Event, JobId, RestoreOutcome};

        let request = application::usecases::RestoreRequest {
            destination: "Backups".into(),
            path: "a/b".into(),
            connection: domain::ConnectionId::new(),
            database: "--foo".into(),
            mode: application::usecases::RestoreMode::Existing,
            confirmation: Some("--foo".into()),
            owners: true,
        };
        let frame = ClientFrame::Command(Box::new(Command::StartRestore {
            job: JobId(3),
            request: request.clone(),
        }));
        let back: ClientFrame = decode(&encode(&frame).expect("encode")).expect("decode");
        assert!(matches!(
            back,
            ClientFrame::Command(c)
                if matches!(&*c, Command::StartRestore { request: r, .. } if *r == request)
        ));
        for event in [
            Event::BackupFinished {
                job: JobId(1),
                outcome: BackupOutcome::Failed("no".into()),
            },
            Event::RestoreFinished {
                job: JobId(3),
                connection: request.connection,
                database: "d".into(),
                outcome: RestoreOutcome::Cancelled("left behind".into()),
            },
            Event::RestoreChecked {
                request: request.clone(),
                result: Err("refused".into()),
            },
        ] {
            let frame = ServerFrame::Event(Box::new(event));
            let text = encode(&frame).expect("encode");
            let back: ServerFrame = decode(&text).expect("decode");
            assert_eq!(encode(&back).expect("encode"), text);
        }
    }
}
#[cfg(test)]
mod chunk_tests {
    use super::*;

    #[test]
    fn a_large_frame_goes_in_pieces_that_join_up_again() {
        // Multi-byte characters and quotes right across the cuts.
        let text = "é\u{1F600}\"\\".repeat(CHUNK_BYTES / 3);
        let event = Event::Notice(Ok(text.clone()));
        let pieces = encode_event(event).expect("encode");
        assert!(pieces.len() > 3, "{}", pieces.len());
        let mut joiner = Joiner::default();
        let (last, first) = pieces.split_last().expect("pieces");
        for piece in first {
            assert!(piece.len() < 3 * CHUNK_BYTES);
            assert!(joiner.push(piece).expect("piece").is_none());
        }
        // Another frame in between does not disturb them.
        let between = encode(&ServerFrame::Rejected { reason: "x".into() }).expect("encode");
        assert!(matches!(
            joiner.push(&between),
            Ok(Some(ServerFrame::Rejected { .. }))
        ));
        let Ok(Some(ServerFrame::Event(event))) = joiner.push(last) else {
            panic!("no frame");
        };
        assert!(matches!(*event, Event::Notice(Ok(back)) if back == text));
    }

    #[test]
    fn a_small_frame_is_one_message() {
        let pieces = encode_event(Event::Notice(Ok("hi".into()))).expect("encode");
        assert_eq!(pieces.len(), 1);
        assert!(matches!(
            Joiner::default().push(&pieces[0]),
            Ok(Some(ServerFrame::Event(_)))
        ));
    }
}
