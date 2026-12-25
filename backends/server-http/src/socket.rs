//! One front end's WebSocket after the handshake.
//!
//! Reading and writing run beside each other, so a `Cancel` is read while a large result is
//! still being sent. A large frame is sent in pieces, and progress and streaming text go between
//! them; other events keep their order.

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Duration;

use backend_local::LocalGateway;
use client_core::{Event, Gateway};
use futures_util::{SinkExt, StreamExt};
use hyper::upgrade::Upgraded;
use hyper_util::rt::TokioIo;
use protocol::{ClientFrame, ServerFrame};
use tokio::sync::{Notify, mpsc};
use tokio::time::Instant;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;

pub(crate) type Socket = WebSocketStream<TokioIo<Upgraded>>;

/// How often the server asks a quiet front end whether it is there.
const PING_EVERY: Duration = Duration::from_secs(30);
/// A front end that has sent nothing, not even an answer to a ping, for this long is gone.
const GONE_AFTER: Duration = Duration::from_secs(90);
/// A front end that takes longer than this to accept one piece is not reading.
const SEND_TIMEOUT: Duration = Duration::from_secs(60);

enum Outgoing {
    /// May go ahead of a large frame.
    Urgent(Message),
    /// In the order given.
    Ordered(Vec<Message>),
}

fn outgoing(event: Event) -> Option<Outgoing> {
    let urgent = protocol::may_overtake(&event);
    let pieces = protocol::encode_event(event).ok()?;
    let mut messages: Vec<Message> = pieces
        .into_iter()
        .map(|t| Message::Text(t.into()))
        .collect();
    match messages.pop() {
        Some(only) if urgent && messages.is_empty() => Some(Outgoing::Urgent(only)),
        Some(last) => {
            messages.push(last);
            Some(Outgoing::Ordered(messages))
        }
        None => None,
    }
}

async fn write<S>(mut sink: S, mut queue: mpsc::UnboundedReceiver<Outgoing>)
where
    S: futures_util::Sink<Message> + Unpin,
{
    let mut urgent: VecDeque<Message> = VecDeque::new();
    let mut ordered: VecDeque<Message> = VecDeque::new();
    let mut ping = tokio::time::interval_at(Instant::now() + PING_EVERY, PING_EVERY);
    loop {
        // Take everything queued, so that urgent messages are seen.
        let mut closed = false;
        loop {
            match queue.try_recv() {
                Ok(Outgoing::Urgent(m)) => urgent.push_back(m),
                Ok(Outgoing::Ordered(m)) => ordered.extend(m),
                Err(mpsc::error::TryRecvError::Empty) => break,
                Err(mpsc::error::TryRecvError::Disconnected) => {
                    closed = true;
                    break;
                }
            }
        }
        let next = urgent.pop_front().or_else(|| ordered.pop_front());
        let message = match next {
            Some(m) => m,
            None if closed => return,
            None => tokio::select! {
                queued = queue.recv() => match queued {
                    Some(Outgoing::Urgent(m)) => m,
                    Some(Outgoing::Ordered(m)) => {
                        ordered.extend(m);
                        continue;
                    }
                    None => return,
                },
                _ = ping.tick() => Message::Ping(Default::default()),
            },
        };
        match tokio::time::timeout(SEND_TIMEOUT, sink.send(message)).await {
            Ok(Ok(())) => {}
            _ => return,
        }
    }
}

/// Passes commands to the gateway and its events back until either side ends. Returns why the
/// front end was refused, if it was.
pub(crate) async fn run(
    socket: &mut Socket,
    gateway: LocalGateway,
    wake: Arc<Notify>,
) -> Option<&'static str> {
    let (sink, mut stream) = socket.split();
    let (queue, queued) = mpsc::unbounded_channel();
    let writer = write(sink, queued);
    // Owns the gateway: when the reading ends, the front end is gone.
    let reader = async move {
        let mut deadline = Instant::now() + GONE_AFTER;
        loop {
            tokio::select! {
                incoming = stream.next() => {
                    deadline = Instant::now() + GONE_AFTER;
                    match incoming {
                        Some(Ok(Message::Text(text))) => match protocol::decode::<ClientFrame>(&text) {
                            Ok(ClientFrame::Command(command)) => gateway.send(*command),
                            _ => return Some("malformed or unexpected frame"),
                        },
                        Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
                        _ => return None, // closed, binary frame or transport error
                    }
                }
                () = wake.notified() => {
                    while let Some(event) = gateway.try_recv() {
                        if let Some(message) = outgoing(event)
                            && queue.send(message).is_err()
                        {
                            return None;
                        }
                    }
                }
                () = tokio::time::sleep_until(deadline) => return None,
            }
        }
    };
    tokio::select! {
        refused = reader => refused,
        () = writer => None,
    }
}

/// Sends one frame on a socket that is not split.
pub(crate) async fn send(socket: &mut Socket, frame: &ServerFrame) -> bool {
    match protocol::encode(frame) {
        Ok(text) => socket.send(Message::Text(text.into())).await.is_ok(),
        Err(_) => false,
    }
}
