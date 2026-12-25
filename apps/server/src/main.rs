//! The server shell: the same wiring as the desktop app, served to web and remote front ends.
//!
//! Settings come from the environment:
//!
//! - `FATHOM_SERVER_BIND`: address to listen on. Default `127.0.0.1:8787` (this machine only).
//!   Anything else needs `FATHOM_SERVER_ALLOW_REMOTE=1`: the connection is plain text, carries
//!   database passwords and query results, so put TLS (a reverse proxy or a tunnel) in front.
//! - `FATHOM_SERVER_TOKEN`: the access token front ends must present. Default: a random one,
//!   printed once on stderr as a ready-to-open URL.
//! - `FATHOM_WEB_DIR`: the web front end's files, served at `/`.

use std::net::SocketAddr;
use std::path::PathBuf;

use anyhow::{Context, bail};
use application::policy::Policy;
use secrecy::SecretString;
use server_http::{Host, ServerConfig, ServerKeys, router_for};

const DEFAULT_BIND: &str = "127.0.0.1:8787";

fn token() -> String {
    std::env::var("FATHOM_SERVER_TOKEN")
        .ok()
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| {
            format!(
                "{}{}",
                uuid::Uuid::new_v4().simple(),
                uuid::Uuid::new_v4().simple()
            )
        })
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let wired = wiring::build(Policy::Hosted)?;

    let bind = std::env::var("FATHOM_SERVER_BIND").unwrap_or_else(|_| DEFAULT_BIND.to_owned());
    let addr: SocketAddr = bind.parse().with_context(|| {
        format!("FATHOM_SERVER_BIND `{bind}` is not an address like 127.0.0.1:8787")
    })?;
    if !addr.ip().is_loopback() {
        if std::env::var("FATHOM_SERVER_ALLOW_REMOTE").as_deref() != Ok("1") {
            bail!(
                "refusing to listen on {addr}: it is not a local address. Set \
                 FATHOM_SERVER_ALLOW_REMOTE=1 if you mean it, and put TLS in front."
            );
        }
        eprintln!("warning: listening on {addr}; traffic is not encrypted unless a proxy adds TLS");
    }

    let keymap = client_core::Keymap::with_overrides(&wired.config.keys);
    for problem in keymap.problems() {
        tracing::warn!(problem = %problem, "keyboard shortcut configuration");
    }

    let token = token();
    let static_dir = std::env::var_os("FATHOM_WEB_DIR").map(PathBuf::from);
    let host = Host::new(wired.use_cases, tokio::runtime::Handle::current());
    let app = router_for(
        host.clone(),
        ServerConfig {
            token: SecretString::from(token.clone()),
            static_dir,
            keys: ServerKeys::from(&keymap),
        },
    );
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .with_context(|| format!("listening on {addr}"))?;
    // With port 0 the system chose one.
    let addr = listener.local_addr().context("reading the address")?;
    // Not logged: the token is a credential. Printed once for the person who started the server.
    eprintln!("Fathom server: http://{addr}/#token={token}");
    tracing::info!(%addr, "server listening");
    let served = axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown())
    .await
    .context("serving");
    // Running jobs are stopped, and get to remove what they left unfinished.
    host.shutdown().await;
    served
}

/// Ctrl-C, or the termination signal a container runtime sends.
async fn shutdown() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        if let Ok(mut terminate) = signal(SignalKind::terminate()) {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {}
                _ = terminate.recv() => {}
            }
            return;
        }
    }
    let _ = tokio::signal::ctrl_c().await;
}
