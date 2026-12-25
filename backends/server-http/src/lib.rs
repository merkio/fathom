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

mod auth;
mod socket;
mod web;

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use application::usecases::UseCases;
use auth::{Gatekeeper, Verdict};
use axum::Router;
use axum::extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade, close_code};
use axum::extract::{ConnectInfo, State};
use axum::http::{Extensions, HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
pub use backend_local::Host;
use protocol::{ClientFrame, DialectInfo, MAX_FRAME_BYTES, ServerFrame, VERSION, Welcome};
use secrecy::SecretString;
use socket::send;
use tokio::sync::Notify;
use tower_http::compression::CompressionLayer;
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
    host: Host,
    token: SecretString,
    gatekeeper: Gatekeeper,
}

/// The routes: `GET /ws` (the protocol), `GET /healthz` and, with `static_dir`, the web front
/// end. Must be called on the tokio runtime that serves them.
pub fn router(use_cases: Arc<UseCases>, config: ServerConfig) -> Router {
    let host = Host::new(use_cases, tokio::runtime::Handle::current());
    router_for(host, config)
}

/// [`router`] over a host the caller keeps, to stop its jobs when the server ends.
///
/// Serve it with `into_make_service_with_connect_info::<SocketAddr>()`, so that wrong tokens
/// slow down only the address they come from.
pub fn router_for(host: Host, config: ServerConfig) -> Router {
    let policy = Arc::new(web::content_security_policy(config.static_dir.as_deref()));
    let state = Arc::new(AppState {
        host,
        token: config.token,
        gatekeeper: Gatekeeper::default(),
    });
    let router = Router::new()
        .route("/ws", get(upgrade))
        .route("/healthz", get(|| async { "ok" }))
        .with_state(state);
    let router = match config.static_dir {
        Some(dir) => router.fallback_service(
            Router::new()
                .fallback_service(ServeDir::new(dir))
                .layer(CompressionLayer::new()),
        ),
        None => router,
    };
    router.layer(axum::middleware::from_fn_with_state(policy, web::headers))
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
    extensions: Extensions,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    if !origin_allowed(&headers) {
        return (StatusCode::FORBIDDEN, "origin not allowed").into_response();
    }
    let from = extensions
        .get::<ConnectInfo<SocketAddr>>()
        .map_or(IpAddr::V4(Ipv4Addr::UNSPECIFIED), |a| a.0.ip());
    ws.max_message_size(MAX_FRAME_BYTES)
        .max_frame_size(MAX_FRAME_BYTES)
        .on_upgrade(move |socket| connection(socket, state, from))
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
async fn handshake(
    socket: &mut WebSocket,
    state: &AppState,
    from: IpAddr,
) -> Result<(), &'static str> {
    let first = tokio::time::timeout(HANDSHAKE_TIMEOUT, socket.recv())
        .await
        .map_err(|_| "handshake timed out")?;
    let Some(Ok(Message::Text(text))) = first else {
        return Err("expected a Hello frame");
    };
    match protocol::decode::<ClientFrame>(&text) {
        Ok(ClientFrame::Hello { version, token }) => {
            if version != VERSION {
                return Err("protocol version mismatch");
            }
            match state
                .gatekeeper
                .check(from, &token, &state.token, HANDSHAKE_TIMEOUT)
                .await
            {
                Verdict::Right => Ok(()),
                Verdict::Wrong => Err("wrong access token"),
                Verdict::TooMany => Err("too many wrong access tokens; try again later"),
            }
        }
        _ => Err("expected a Hello frame"),
    }
}

async fn connection(mut socket: WebSocket, state: Arc<AppState>, from: IpAddr) {
    if let Err(reason) = handshake(&mut socket, &state, from).await {
        tracing::warn!(reason, "front end rejected");
        reject(&mut socket, reason).await;
        return;
    }
    let uc = state.host.use_cases();
    let welcome = Welcome {
        version: VERSION,
        dialects: uc
            .dialects()
            .into_iter()
            .map(|(kind, dialect)| DialectInfo::new(kind, &dialect))
            .collect(),
        llm_providers: uc.llm_providers(),
        host: uc.host_info(),
    };
    if !send(&mut socket, &ServerFrame::Welcome(welcome)).await {
        return;
    }
    tracing::info!("front end connected");

    let wake = Arc::new(Notify::new());
    let waker = wake.clone();
    let gateway = state.host.connect(Arc::new(move || waker.notify_one()));
    // Dropping the gateway, when this ends, closes the front end's sessions.
    if let Some(reason) = socket::run(&mut socket, gateway, wake).await {
        reject(&mut socket, reason).await;
    }
    tracing::info!("front end disconnected");
}
