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
use secrecy::SecretString;
use server_http::{ServerConfig, router};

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
    let wired = wiring::build()?;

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

    let token = token();
    let static_dir = std::env::var_os("FATHOM_WEB_DIR").map(PathBuf::from);
    let app = router(
        wired.use_cases,
        ServerConfig {
            token: SecretString::from(token.clone()),
            static_dir,
        },
    );
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .with_context(|| format!("listening on {addr}"))?;
    // Not logged: the token is a credential. Printed once for the person who started the server.
    eprintln!("Fathom server: http://{addr}/#token={token}");
    tracing::info!(%addr, "server listening");
    axum::serve(listener, app)
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await
        .context("serving")
}
