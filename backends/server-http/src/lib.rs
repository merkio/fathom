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
mod upgrade;
mod web;

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use application::usecases::UseCases;
use auth::{Gatekeeper, Verdict};
use axum::Router;
use axum::extract::{ConnectInfo, Request, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
pub use backend_local::Host;
use futures_util::SinkExt;
use hyper_util::rt::TokioIo;
pub use protocol::ServerKeys;
use protocol::{ClientFrame, DialectInfo, MAX_FRAME_BYTES, ServerFrame, VERSION, Welcome};
use secrecy::SecretString;
use socket::{Socket, send};
use tokio::sync::Notify;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use tokio_tungstenite::tungstenite::protocol::{CloseFrame, Role, WebSocketConfig};
use tower_http::compression::CompressionLayer;
use tower_http::services::ServeDir;
use upgrade::{Place, Waiting};

/// How long a new connection has to send its `Hello`.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);

pub struct ServerConfig {
    /// Every connection must present this in its `Hello`.
    pub token: SecretString,
    /// Files of the web front end, served at `/` when set.
    pub static_dir: Option<PathBuf>,
    /// The keyboard shortcuts front ends are told about.
    pub keys: ServerKeys,
}

struct AppState {
    host: Host,
    token: SecretString,
    keys: ServerKeys,
    gatekeeper: Gatekeeper,
    waiting: Waiting,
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
    let state = Arc::new(AppState {
        host,
        token: config.token,
        keys: config.keys,
        gatekeeper: Gatekeeper::default(),
        waiting: Waiting::default(),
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
    router.layer(axum::middleware::from_fn(web::headers))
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

async fn upgrade(State(state): State<Arc<AppState>>, request: Request) -> Response {
    if !origin_allowed(request.headers()) {
        return (StatusCode::FORBIDDEN, "origin not allowed").into_response();
    }
    let from = request
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map_or(IpAddr::V4(Ipv4Addr::UNSPECIFIED), |a| a.0.ip());
    let Some(place) = state.waiting.enter(from) else {
        tracing::warn!("too many front ends waiting to say hello");
        return (StatusCode::SERVICE_UNAVAILABLE, "too many connections").into_response();
    };
    let (response, upgraded) = match upgrade::accept(request) {
        Ok(accepted) => accepted,
        Err(refused) => return *refused,
    };
    tokio::spawn(async move {
        if let Ok(upgraded) = upgraded.await {
            connection(TokioIo::new(upgraded), state, from, place).await;
        }
    });
    response
}

/// A WebSocket on a connection whose upgrade is done.
async fn websocket(stream: TokioIo<hyper::upgrade::Upgraded>) -> Socket {
    let limits = WebSocketConfig::default()
        .max_message_size(Some(MAX_FRAME_BYTES))
        .max_frame_size(Some(MAX_FRAME_BYTES));
    WebSocketStream::from_raw_socket(stream, Role::Server, Some(limits)).await
}

async fn reject(socket: &mut Socket, reason: &str) {
    let refusal = async {
        send(
            socket,
            &ServerFrame::Rejected {
                reason: reason.to_owned(),
            },
        )
        .await;
        let _ = socket
            .send(Message::Close(Some(CloseFrame {
                code: CloseCode::Policy,
                reason: reason.to_owned().into(),
            })))
            .await;
    };
    // A sender that does not read is not waited for.
    let _ = tokio::time::timeout(HANDSHAKE_TIMEOUT, refusal).await;
}

/// The first message: `Hello` with the right version and token, within the timeout.
async fn handshake(
    stream: &mut TokioIo<hyper::upgrade::Upgraded>,
    state: &AppState,
    from: IpAddr,
) -> Result<(), &'static str> {
    let text = tokio::time::timeout(HANDSHAKE_TIMEOUT, upgrade::first_message(stream))
        .await
        .map_err(|_| "handshake timed out")??;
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

async fn connection(
    mut stream: TokioIo<hyper::upgrade::Upgraded>,
    state: Arc<AppState>,
    from: IpAddr,
    place: Place,
) {
    let accepted = handshake(&mut stream, &state, from).await;
    let mut socket = websocket(stream).await;
    if let Err(reason) = accepted {
        tracing::warn!(reason, "front end rejected");
        reject(&mut socket, reason).await;
        return;
    }
    // Known now: no longer one of those waiting.
    drop(place);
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
        keys: state.keys.clone(),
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
