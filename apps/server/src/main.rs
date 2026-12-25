//! The server shell: the same wiring as the desktop app, served to web and remote front ends.
//!
//! Settings come from the environment:
//!
//! - `FATHOM_SERVER_BIND`: address to listen on. Default `127.0.0.1:8787` (this machine only).
//!   Anything else needs `FATHOM_SERVER_ALLOW_REMOTE=1`: the connection is plain text, carries
//!   database passwords and query results, so put TLS (a reverse proxy or a tunnel) in front.
//! - `FATHOM_SERVER_TOKEN`: the access token front ends must present, or
//! - `FATHOM_SERVER_TOKEN_FILE`: a file that holds it (a container secret). Default: a random
//!   one, printed once on stderr as a ready-to-open URL. A token that was given is never
//!   printed.
//! - `FATHOM_WEB_DIR`: the web front end's files, served at `/`.
//!
//! `fathom-server healthcheck` asks the running server whether it is up (for a container's
//! health check, so that the image needs no HTTP client).

use std::io::{Read, Write};
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream};
use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context, bail};
use application::policy::Policy;
use secrecy::{ExposeSecret, SecretString};
use server_http::{Host, ServerConfig, ServerKeys, router_for};

const DEFAULT_BIND: &str = "127.0.0.1:8787";

/// Where the token front ends must present comes from.
#[derive(Debug)]
struct Token {
    value: SecretString,
    /// Made here, so it has to be shown to whoever started the server.
    generated: bool,
}

/// `env` and `read` stand for the environment and the file system.
fn token(
    env: impl Fn(&str) -> Option<String>,
    read: impl Fn(&str) -> std::io::Result<String>,
) -> anyhow::Result<Token> {
    let given = |name: &str| env(name).filter(|v| !v.is_empty());
    let value = match (
        given("FATHOM_SERVER_TOKEN"),
        given("FATHOM_SERVER_TOKEN_FILE"),
    ) {
        (Some(_), Some(_)) => {
            bail!("set FATHOM_SERVER_TOKEN or FATHOM_SERVER_TOKEN_FILE, not both")
        }
        (Some(token), None) => Some(token),
        (None, Some(path)) => {
            let text = read(&path).with_context(|| format!("reading the token file {path}"))?;
            let token = text.trim();
            if token.is_empty() {
                bail!("the token file {path} is empty");
            }
            Some(token.to_owned())
        }
        (None, None) => None,
    };
    let generated = value.is_none();
    let value = value.unwrap_or_else(|| {
        format!(
            "{}{}",
            uuid::Uuid::new_v4().simple(),
            uuid::Uuid::new_v4().simple()
        )
    });
    Ok(Token {
        value: SecretString::from(value),
        generated,
    })
}

fn bind_address(bind: &str) -> anyhow::Result<SocketAddr> {
    bind.parse().with_context(|| {
        format!("FATHOM_SERVER_BIND `{bind}` is not an address like 127.0.0.1:8787")
    })
}

/// Whether the server listening on `addr` answers `GET /healthz`. One that listens on every
/// address is asked on this machine.
fn healthy(mut addr: SocketAddr) -> anyhow::Result<()> {
    if addr.ip().is_unspecified() {
        addr.set_ip(match addr {
            SocketAddr::V4(_) => Ipv4Addr::LOCALHOST.into(),
            SocketAddr::V6(_) => Ipv6Addr::LOCALHOST.into(),
        });
    }
    let timeout = Duration::from_secs(5);
    let mut stream = TcpStream::connect_timeout(&addr, timeout)
        .with_context(|| format!("connecting to {addr}"))?;
    stream.set_read_timeout(Some(timeout))?;
    stream.set_write_timeout(Some(timeout))?;
    // In one piece: a server may answer, and close, as soon as it has the first one.
    let request = format!("GET /healthz HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n");
    stream.write_all(request.as_bytes())?;
    let mut answer = [0u8; 12];
    stream
        .read_exact(&mut answer)
        .context("reading the answer")?;
    if &answer != b"HTTP/1.1 200" {
        bail!("the server answered {}", String::from_utf8_lossy(&answer));
    }
    Ok(())
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let bind = std::env::var("FATHOM_SERVER_BIND").unwrap_or_else(|_| DEFAULT_BIND.to_owned());
    match std::env::args().nth(1).as_deref() {
        None => {}
        Some("healthcheck") => return healthy(bind_address(&bind)?),
        Some(other) => bail!("unknown argument `{other}` (only `healthcheck` is known)"),
    }
    // Before anything is opened: a token that cannot be read is said at once.
    let token = token(
        |name| std::env::var(name).ok(),
        |path| std::fs::read_to_string(path),
    )?;
    let wired = wiring::build(Policy::Hosted)?;

    let addr = bind_address(&bind)?;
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

    let static_dir = std::env::var_os("FATHOM_WEB_DIR").map(PathBuf::from);
    let host = Host::new(wired.use_cases, tokio::runtime::Handle::current());
    let app = router_for(
        host.clone(),
        ServerConfig {
            token: token.value.clone(),
            static_dir,
            keys: ServerKeys::from(&keymap),
        },
    );
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .with_context(|| format!("listening on {addr}"))?;
    // With port 0 the system chose one.
    let addr = listener.local_addr().context("reading the address")?;
    // Not logged: the token is a credential. One made here is printed once for the person who
    // started the server; one that was given is not repeated (a container keeps its output).
    if token.generated {
        eprintln!(
            "Fathom server: http://{addr}/#token={}",
            token.value.expose_secret()
        );
    } else {
        eprintln!("Fathom server: http://{addr}/");
    }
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

#[cfg(test)]
mod tests {
    use std::net::TcpListener;

    use super::*;

    fn from(vars: &[(&str, &str)], file: Option<&str>) -> anyhow::Result<Token> {
        token(
            |name| {
                vars.iter()
                    .find(|(n, _)| *n == name)
                    .map(|(_, v)| (*v).to_owned())
            },
            |_| {
                file.map(str::to_owned)
                    .ok_or_else(|| std::io::Error::from(std::io::ErrorKind::NotFound))
            },
        )
    }

    #[test]
    fn the_token_comes_from_the_environment_a_file_or_chance() {
        let given = from(&[("FATHOM_SERVER_TOKEN", "abc")], None).map(|t| t.generated);
        assert!(!given.expect("given"));
        let read = from(
            &[("FATHOM_SERVER_TOKEN_FILE", "/run/secrets/t")],
            Some("from-file\n"),
        )
        .expect("read");
        assert_eq!(read.value.expose_secret(), "from-file");
        assert!(!read.generated);
        let made = from(&[("FATHOM_SERVER_TOKEN", "")], None).expect("made");
        assert!(made.generated);
        assert_eq!(made.value.expose_secret().len(), 64);
    }

    #[test]
    fn a_token_file_that_cannot_be_used_stops_the_server_without_quoting_it() {
        let file = [("FATHOM_SERVER_TOKEN_FILE", "/t")];
        assert!(from(&file, None).is_err());
        assert!(from(&file, Some("  \n")).is_err());
        let both = [
            ("FATHOM_SERVER_TOKEN", "secret-1"),
            ("FATHOM_SERVER_TOKEN_FILE", "/t"),
        ];
        let error = from(&both, Some("secret-2")).expect_err("both");
        assert!(!format!("{error:#}").contains("secret"), "{error:#}");
    }

    #[test]
    fn the_health_check_asks_the_server_on_this_machine() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().expect("address").port();
        let serving = std::thread::spawn(move || {
            for answer in ["HTTP/1.1 200 OK", "HTTP/1.1 503 Service Unavailable"] {
                let (mut stream, _) = listener.accept().expect("accept");
                let mut asked = Vec::new();
                let mut piece = [0u8; 256];
                while !asked.ends_with(b"\r\n\r\n") {
                    let n = stream.read(&mut piece).expect("read");
                    assert!(n > 0, "closed before the request ended");
                    asked.extend_from_slice(&piece[..n]);
                }
                assert!(asked.starts_with(b"GET /healthz "));
                // In one piece: the asker hangs up once it has read the status.
                let response = format!("{answer}\r\ncontent-length: 0\r\n\r\n");
                stream.write_all(response.as_bytes()).expect("answer");
            }
        });
        let everywhere: SocketAddr = format!("0.0.0.0:{port}").parse().expect("address");
        healthy(everywhere).expect("healthy");
        assert!(healthy(everywhere).is_err());
        serving.join().expect("served");
        assert!(healthy(everywhere).is_err(), "nothing listens");
    }
}
