//! A [`Gateway`] to a remote `fathom-server`, over one WebSocket. Works natively and in a
//! browser (wasm).
//!
//! Connecting is asynchronous and the presenter needs the server's [`Welcome`] (database
//! dialects, LLM providers) before it can exist, so there are two steps:
//!
//! 1. [`RemoteConnection::connect`], then [`RemoteConnection::poll`] each frame until it says
//!    `Ready` (show "Connecting..." meanwhile) or `Failed`.
//! 2. [`RemoteConnection::into_gateway`] gives the [`Gateway`] for a `Client`.
//!
//! Native builds speak `ws://` only (no TLS stack is linked in): reach a remote machine through
//! an SSH tunnel or run the front end in a browser, which handles `wss://` itself.

use std::cell::{Cell, RefCell};

use client_core::{Command, Event, Gateway, Notify};
use ewebsock::{Options, WsEvent, WsMessage, WsReceiver, WsSender};
use protocol::{ClientFrame, MAX_FRAME_BYTES, ServerFrame, VERSION, Welcome};
use secrecy::SecretString;

/// Where a connection attempt stands.
#[derive(Debug)]
pub enum Progress {
    Waiting,
    Ready(Welcome),
    Failed(String),
}

/// A WebSocket that has been opened but not yet accepted by the server.
pub struct RemoteConnection {
    sender: WsSender,
    receiver: WsReceiver,
    token: Option<SecretString>,
}

impl RemoteConnection {
    /// Starts connecting to `url` (for example `ws://127.0.0.1:8787/ws`). `wake` is called when
    /// something arrives, so the UI can poll.
    pub fn connect(url: &str, token: SecretString, wake: Notify) -> Result<Self, String> {
        let options = Options {
            max_incoming_frame_size: MAX_FRAME_BYTES,
            ..Options::default()
        };
        let (sender, receiver) = ewebsock::connect_with_wakeup(url, options, move || wake())?;
        Ok(Self {
            sender,
            receiver,
            token: Some(token),
        })
    }

    /// Advances the handshake. Stops at the `Welcome`; anything after it stays queued for the
    /// gateway.
    pub fn poll(&mut self) -> Progress {
        while let Some(event) = self.receiver.try_recv() {
            match event {
                WsEvent::Opened => {
                    if let Some(token) = self.token.take() {
                        send(
                            &mut self.sender,
                            &ClientFrame::Hello {
                                version: VERSION,
                                token,
                            },
                        );
                    }
                }
                WsEvent::Message(WsMessage::Text(text)) => match protocol::decode(&text) {
                    Ok(ServerFrame::Welcome(welcome)) => return Progress::Ready(welcome),
                    Ok(ServerFrame::Rejected { reason }) => {
                        return Progress::Failed(format!(
                            "The server refused the connection: {reason}"
                        ));
                    }
                    Ok(ServerFrame::Event(_) | ServerFrame::Chunk { .. }) | Err(_) => {
                        return Progress::Failed("The server sent something unexpected.".into());
                    }
                },
                WsEvent::Error(e) => return Progress::Failed(format!("Could not connect: {e}")),
                WsEvent::Closed => {
                    return Progress::Failed("The server closed the connection.".into());
                }
                WsEvent::Message(_) => {}
            }
        }
        Progress::Waiting
    }

    /// The connection, now that the server accepted it.
    pub fn into_gateway(self) -> RemoteGateway {
        RemoteGateway {
            sender: RefCell::new(self.sender),
            receiver: self.receiver,
            joiner: RefCell::default(),
            lost: Cell::new(false),
        }
    }
}

fn send(sender: &mut WsSender, frame: &ClientFrame) {
    if let Ok(text) = protocol::encode(frame) {
        sender.send(WsMessage::Text(text));
    }
}

/// The accepted connection as a [`Gateway`]. When the connection is lost, the next `try_recv`
/// yields one `Notice` error, and later commands are dropped.
pub struct RemoteGateway {
    sender: RefCell<WsSender>,
    receiver: WsReceiver,
    /// The pieces of a large frame.
    joiner: RefCell<protocol::Joiner>,
    lost: Cell<bool>,
}

impl RemoteGateway {
    fn lose(&self, why: &str) -> Event {
        self.lost.set(true);
        Event::Notice(Err(format!("Lost the connection to the server: {why}")))
    }
}

impl Gateway for RemoteGateway {
    fn send(&self, command: Command) {
        if self.lost.get() {
            return;
        }
        send(
            &mut self.sender.borrow_mut(),
            &ClientFrame::Command(Box::new(command)),
        );
    }

    fn try_recv(&self) -> Option<Event> {
        loop {
            match self.receiver.try_recv()? {
                WsEvent::Message(WsMessage::Text(text)) => {
                    match self.joiner.borrow_mut().push(&text) {
                        Ok(Some(ServerFrame::Event(event))) => return Some(*event),
                        Ok(Some(ServerFrame::Rejected { reason })) => {
                            return Some(self.lose(&reason));
                        }
                        Ok(_) | Err(_) => {}
                    }
                }
                WsEvent::Error(e) if !self.lost.get() => return Some(self.lose(&e)),
                WsEvent::Closed if !self.lost.get() => return Some(self.lose("closed")),
                _ => {}
            }
        }
    }
}
