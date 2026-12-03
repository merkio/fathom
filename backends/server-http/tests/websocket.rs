//! The server end to end: a real WebSocket client against a server on an ephemeral port, with
//! fake drivers and in-memory adapters behind it.
#![allow(clippy::expect_used, clippy::unwrap_used)] // test helpers

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use application::ports::SystemClock;
use application::registry::{DriverRegistry, LlmRegistry};
use application::usecases::{ExecuteOptions, Ports, UseCases};
use client_core::{Command, Event};
use futures::{SinkExt, StreamExt};
use protocol::{ClientFrame, ServerFrame, VERSION};
use secrecy::SecretString;
use server_http::{ServerConfig, router};
use test_support::{
    FakeDriver, InMemoryConnections, InMemoryHistory, InMemorySavedQueries, InMemorySecrets,
    InMemorySettings,
};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;

const TOKEN: &str = "s3cret-token";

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

type Client =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn connect(addr: SocketAddr) -> Client {
    let (ws, _) = tokio_tungstenite::connect_async(format!("ws://{addr}/ws"))
        .await
        .expect("connect");
    ws
}

async fn say(ws: &mut Client, frame: &ClientFrame) {
    let text = protocol::encode(frame).expect("encode");
    ws.send(Message::Text(text.into())).await.expect("send");
}

async fn hear(ws: &mut Client) -> Option<ServerFrame> {
    let next = tokio::time::timeout(Duration::from_secs(5), ws.next())
        .await
        .expect("timed out");
    match next {
        Some(Ok(Message::Text(text))) => Some(protocol::decode(&text).expect("decode")),
        _ => None,
    }
}

fn hello(version: u32, token: &str) -> ClientFrame {
    ClientFrame::Hello {
        version,
        token: SecretString::from(token),
    }
}

#[tokio::test]
async fn a_valid_hello_gets_a_welcome_and_commands_get_events() {
    let addr = start().await;
    let mut ws = connect(addr).await;
    say(&mut ws, &hello(VERSION, TOKEN)).await;
    let Some(ServerFrame::Welcome(welcome)) = hear(&mut ws).await else {
        panic!("expected a Welcome");
    };
    assert_eq!(welcome.version, VERSION);
    assert_eq!(welcome.dialects.len(), 1);

    say(
        &mut ws,
        &ClientFrame::Command(Box::new(Command::LoadConnections)),
    )
    .await;
    let Some(ServerFrame::Event(event)) = hear(&mut ws).await else {
        panic!("expected an event");
    };
    assert!(matches!(*event, Event::Connections(Ok(_))));
}

#[tokio::test]
async fn a_wrong_token_is_rejected_and_nothing_runs() {
    let addr = start().await;
    let mut ws = connect(addr).await;
    say(&mut ws, &hello(VERSION, "guess")).await;
    let Some(ServerFrame::Rejected { reason }) = hear(&mut ws).await else {
        panic!("expected a rejection");
    };
    assert!(reason.contains("token"), "{reason}");
    // Commands after a failed handshake go nowhere: the server has closed the connection.
    let text = protocol::encode(&ClientFrame::Command(Box::new(Command::LoadConnections)))
        .expect("encode");
    let _ = ws.send(Message::Text(text.into())).await;
    loop {
        match hear(&mut ws).await {
            Some(ServerFrame::Event(_)) => panic!("an event reached an unauthenticated client"),
            Some(_) => {}
            None => break,
        }
    }
}

#[tokio::test]
async fn a_different_protocol_version_is_rejected() {
    let addr = start().await;
    let mut ws = connect(addr).await;
    say(&mut ws, &hello(VERSION + 1, TOKEN)).await;
    assert!(matches!(
        hear(&mut ws).await,
        Some(ServerFrame::Rejected { .. })
    ));
}

#[tokio::test]
async fn a_command_before_the_hello_is_rejected() {
    let addr = start().await;
    let mut ws = connect(addr).await;
    say(
        &mut ws,
        &ClientFrame::Command(Box::new(Command::LoadConnections)),
    )
    .await;
    assert!(matches!(
        hear(&mut ws).await,
        Some(ServerFrame::Rejected { .. })
    ));
}

#[tokio::test]
async fn garbage_after_the_handshake_closes_the_connection() {
    let addr = start().await;
    let mut ws = connect(addr).await;
    say(&mut ws, &hello(VERSION, TOKEN)).await;
    assert!(matches!(hear(&mut ws).await, Some(ServerFrame::Welcome(_))));
    ws.send(Message::Text("{not json".into()))
        .await
        .expect("send");
    assert!(matches!(
        hear(&mut ws).await,
        Some(ServerFrame::Rejected { .. })
    ));
}

#[tokio::test]
async fn a_foreign_browser_origin_is_refused() {
    let addr = start().await;
    let mut request = format!("ws://{addr}/ws")
        .into_client_request()
        .expect("request");
    request
        .headers_mut()
        .insert("Origin", "https://evil.example".parse().unwrap());
    let result = tokio_tungstenite::connect_async(request).await;
    assert!(result.is_err(), "a page on another site must not connect");

    let mut own = format!("ws://{addr}/ws")
        .into_client_request()
        .expect("request");
    own.headers_mut()
        .insert("Origin", format!("http://{addr}").parse().unwrap());
    assert!(tokio_tungstenite::connect_async(own).await.is_ok());
}
