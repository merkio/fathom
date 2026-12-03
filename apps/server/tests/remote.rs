//! A client over a real WebSocket: `backend-remote` against `server-http`, with fakes behind the
//! use cases. This is the whole remote path a web or remote front end takes, minus the drawing.
#![allow(clippy::expect_used)] // test helpers

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use application::ports::SystemClock;
use application::registry::{DriverRegistry, LlmRegistry};
use application::usecases::{ExecuteOptions, Ports, UseCases};
use backend_remote::{Progress, RemoteConnection, RemoteGateway};
use client_core::{Command, Event, Gateway};
use secrecy::SecretString;
use server_http::{ServerConfig, router};
use test_support::{
    FakeDriver, InMemoryConnections, InMemoryHistory, InMemorySavedQueries, InMemorySecrets,
    InMemorySettings,
};

const TOKEN: &str = "remote-test-token";

async fn start() -> SocketAddr {
    let mut drivers = DriverRegistry::new();
    drivers.register(Arc::new(FakeDriver::new("fake")));
    let use_cases = UseCases::new(
        Ports {
            connections: Arc::new(InMemoryConnections::default()),
            history: Arc::new(InMemoryHistory::default()),
            secrets: Arc::new(InMemorySecrets::default()),
            clock: Arc::new(SystemClock),
            drivers: Arc::new(drivers),
            providers: Arc::new(LlmRegistry::new()),
            settings: Arc::new(InMemorySettings::default()),
            saved_queries: Arc::new(InMemorySavedQueries::default()),
        },
        ExecuteOptions::default(),
    );
    let app = router(
        Arc::new(use_cases),
        ServerConfig {
            token: SecretString::from(TOKEN),
            static_dir: None,
        },
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        axum::serve(listener, app).await.ok();
    });
    addr
}

/// Polls the handshake the way a UI does, once per "frame".
fn handshake(addr: SocketAddr, token: &str) -> Progress {
    let mut connection = RemoteConnection::connect(
        &format!("ws://{addr}/ws"),
        SecretString::from(token),
        Arc::new(|| {}),
    )
    .expect("connect");
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        match connection.poll() {
            Progress::Waiting if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(10));
            }
            other => return other,
        }
    }
}

fn gateway(addr: SocketAddr) -> RemoteGateway {
    let mut connection = RemoteConnection::connect(
        &format!("ws://{addr}/ws"),
        SecretString::from(TOKEN),
        Arc::new(|| {}),
    )
    .expect("connect");
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if let Progress::Ready(_) = connection.poll() {
            return connection.into_gateway();
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("never became ready");
}

fn next(gateway: &RemoteGateway) -> Event {
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if let Some(event) = gateway.try_recv() {
            return event;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("no event arrived");
}

// The ewebsock native client uses its own threads and blocking I/O, so the tests run it from
// plain threads (`spawn_blocking`) while the server runs on the test runtime.

#[tokio::test(flavor = "multi_thread")]
async fn the_handshake_yields_the_dialects_and_commands_get_events() {
    let addr = start().await;
    tokio::task::spawn_blocking(move || {
        let Progress::Ready(welcome) = handshake(addr, TOKEN) else {
            panic!("not ready");
        };
        assert_eq!(welcome.dialects.len(), 1);

        let gateway = gateway(addr);
        gateway.send(Command::LoadConnections);
        assert!(matches!(next(&gateway), Event::Connections(Ok(_))));
    })
    .await
    .expect("join");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_wrong_token_fails_the_handshake_with_the_reason() {
    let addr = start().await;
    let progress = tokio::task::spawn_blocking(move || handshake(addr, "nope"))
        .await
        .expect("join");
    let Progress::Failed(reason) = progress else {
        panic!("expected a failure, got {progress:?}");
    };
    assert!(reason.contains("token"), "{reason}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_that_is_not_there_fails_instead_of_hanging() {
    // Nothing listens on this port (it was just released).
    let addr = {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        l.local_addr().expect("addr")
    };
    let progress = tokio::task::spawn_blocking(move || handshake(addr, TOKEN))
        .await
        .expect("join");
    assert!(matches!(progress, Progress::Failed(_)), "{progress:?}");
}
