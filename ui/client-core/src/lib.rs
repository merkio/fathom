//! Everything a front end needs except drawing: screen state and behaviour (`Presenter`), the
//! command/event messages, shortcut bindings, and the `Gateway` seam to whatever runs the use
//! cases. No UI framework, no async runtime: egui, a web view or any other toolkit plugs in at the
//! top, an in-process or remote backend at the bottom.

pub mod ai;
pub mod bridge;
pub mod client;
pub mod form;
pub mod inline;
pub mod keymap;
pub mod presenter;

pub use bridge::{
    AiAsk, AiId, AiTask, BackupOutcome, Command, Event, ExportDone, ExportOutcome, ExportSource,
    JobId, JobInfo, JobKind, JobStatus, RestoreOutcome, SessionId, TabId,
};
pub use client::{Client, Gateway, Notify};
pub use keymap::{Action, Key, Keymap, Shortcut};
pub use presenter::Presenter;
