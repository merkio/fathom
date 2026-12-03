//! Serves the use cases to remote front ends over WebSocket.
//!
//! Each WebSocket connection is one front end with its own sessions: the first frame must be a
//! `Hello` carrying the protocol version and the access token; after the `Welcome`, the front end
//! sends `Command` frames and receives `Event` frames, exactly like the in-process gateway.
//!
//! Safe defaults live in the caller (`apps/server` binds to localhost); this crate adds what any
//! deployment needs: a required token, an `Origin` check, frame size limits and a handshake
//! timeout. It does not terminate TLS: put it behind a reverse proxy or a tunnel to leave the
//! machine.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use application::usecases::UseCases;
use axum::Router;
use axum::extract::State;
use axum::extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade, close_code};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use backend_local::LocalGateway;
use client_core::Gateway;
use protocol::{ClientFrame, DialectInfo, MAX_FRAME_BYTES, ServerFrame, VERSION, Welcome};
use secrecy::{ExposeSecret, SecretString};
use tokio::sync::Notify;
use tower_http::services::ServeDir;

/// How long a new connection has to send its `Hello`.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);

pub struct ServerConfig {
    /// Every connection must present this in its `Hello`.
    pub token: SecretString,
    /// Files of the web front end, served at `/` when set.
    pub static_dir: Option<PathBuf>,
}

struct AppState {
    use_cases: Arc<UseCases>,
    token: SecretString,
}

/// The routes: `GET /ws` (the protocol) and, with `static_dir`, the web front end.
pub fn router(use_cases: Arc<UseCases>, config: ServerConfig) -> Router {
    let state = Arc::new(AppState {
        use_cases,
        token: config.token,
    });
    let router = Router::new().route("/ws", get(upgrade)).with_state(state);
    match config.static_dir {
        Some(dir) => router.fallback_service(ServeDir::new(dir)),
        None => router,
    }
}

/// A browser sends `Origin` on WebSocket handshakes; it must be this server's own origin, so a
/// page on another site cannot drive a local server through the user's browser.
fn origin_allowed(headers: &HeaderMap) -> bool {
    let Some(origin) = headers.get(header::ORIGIN) else {
        return true; // not a browser
    };
    let (Ok(origin), Some(Ok(host))) = (
        origin.to_str(),
        headers.get(header::HOST).map(|h| h.to_str()),
    ) else {
        return false;
    };
    origin
        .split_once("://")
        .is_some_and(|(_, authority)| authority.eq_ignore_ascii_case(host))
}

async fn upgrade(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    if !origin_allowed(&headers) {
        return (StatusCode::FORBIDDEN, "origin not allowed").into_response();
    }
    ws.max_message_size(MAX_FRAME_BYTES)
        .max_frame_size(MAX_FRAME_BYTES)
        .on_upgrade(move |socket| connection(socket, state))
}

/// Equal without stopping at the first difference.
fn same_token(given: &str, expected: &str) -> bool {
    given.len() == expected.len()
        && given
            .bytes()
            .zip(expected.bytes())
            .fold(0u8, |diff, (a, b)| diff | (a ^ b))
            == 0
}

async fn send(socket: &mut WebSocket, frame: &ServerFrame) -> bool {
    match protocol::encode(frame) {
        Ok(text) => socket.send(Message::Text(text.into())).await.is_ok(),
        Err(_) => false,
    }
}

async fn reject(socket: &mut WebSocket, reason: &str) {
    send(
        socket,
        &ServerFrame::Rejected {
            reason: reason.to_owned(),
        },
    )
    .await;
    let _ = socket
        .send(Message::Close(Some(CloseFrame {
            code: close_code::POLICY,
            reason: reason.to_owned().into(),
        })))
        .await;
}

/// The first frame: `Hello` with the right version and token, within the timeout.
async fn handshake(socket: &mut WebSocket, state: &AppState) -> Result<(), &'static str> {
    let first = tokio::time::timeout(HANDSHAKE_TIMEOUT, socket.recv())
        .await
        .map_err(|_| "handshake timed out")?;
    let Some(Ok(Message::Text(text))) = first else {
        return Err("expected a Hello frame");
    };
    match protocol::decode::<ClientFrame>(&text) {
        Ok(ClientFrame::Hello { version, token }) => {
            if version != VERSION {
                Err("protocol version mismatch")
            } else if !same_token(token.expose_secret(), state.token.expose_secret()) {
                Err("wrong access token")
            } else {
                Ok(())
            }
        }
        _ => Err("expected a Hello frame"),
    }
}

async fn connection(mut socket: WebSocket, state: Arc<AppState>) {
    if let Err(reason) = handshake(&mut socket, &state).await {
        tracing::warn!(reason, "front end rejected");
        reject(&mut socket, reason).await;
        return;
    }
    let uc = state.use_cases.clone();
    let welcome = Welcome {
        version: VERSION,
        dialects: uc
            .dialects()
            .into_iter()
            .map(|(kind, dialect)| DialectInfo::new(kind, &dialect))
            .collect(),
        llm_providers: uc.llm_providers(),
    };
    if !send(&mut socket, &ServerFrame::Welcome(welcome)).await {
        return;
    }
    tracing::info!("front end connected");

    let wake = Arc::new(Notify::new());
    let waker = wake.clone();
    let gateway = LocalGateway::spawn(uc, Arc::new(move || waker.notify_one()));

    loop {
        tokio::select! {
            incoming = socket.recv() => match incoming {
                Some(Ok(Message::Text(text))) => match protocol::decode::<ClientFrame>(&text) {
                    Ok(ClientFrame::Command(command)) => gateway.send(*command),
                    _ => {
                        reject(&mut socket, "malformed or unexpected frame").await;
                        break;
                    }
                },
                Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
                _ => break, // closed, binary frame or transport error
            },
            () = wake.notified() => {
                while let Some(event) = gateway.try_recv() {
                    if !send(&mut socket, &ServerFrame::Event(Box::new(event))).await {
                        return;
                    }
                }
            }
        }
    }
    tracing::info!("front end disconnected");
}
