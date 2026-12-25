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
            keys: Default::default(),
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

// ---- HTTP ----------------------------------------------------------------------------------

use std::time::Instant;

use tokio::io::{AsyncReadExt, AsyncWriteExt};

fn use_cases(driver: Arc<dyn application::ports::DatabaseDriver>) -> Arc<UseCases> {
    let mut drivers = DriverRegistry::new();
    drivers.register(driver);
    Arc::new(UseCases::new(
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
    ))
}

async fn serve(app: axum::Router) -> SocketAddr {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        axum::serve(listener, app).await.ok();
    });
    addr
}

/// The head of the answer to a `GET`, lower-cased, and the body.
async fn get(addr: SocketAddr, path: &str, extra: &str) -> (String, Vec<u8>) {
    let mut stream = tokio::net::TcpStream::connect(addr).await.expect("connect");
    let request =
        format!("GET {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n{extra}\r\n");
    stream.write_all(request.as_bytes()).await.expect("send");
    let mut answer = Vec::new();
    stream.read_to_end(&mut answer).await.expect("read");
    let end = answer
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .expect("a head");
    let head = String::from_utf8_lossy(&answer[..end]).to_ascii_lowercase();
    (head, answer[end + 4..].to_vec())
}

#[tokio::test]
async fn files_are_served_with_their_headers_and_compressed() {
    let dir = tempfile::tempdir().expect("dir");
    std::fs::create_dir(dir.path().join("assets")).expect("assets");
    std::fs::write(
        dir.path().join("index.html"),
        "<!doctype html><script>boot()</script>",
    )
    .expect("index");
    std::fs::write(
        dir.path().join("assets/app-Ab12_cd9.js"),
        "x();\n".repeat(500),
    )
    .expect("js");
    let app = router(
        use_cases(Arc::new(FakeDriver::new("fake"))),
        ServerConfig {
            keys: Default::default(),
            token: SecretString::from(TOKEN),
            static_dir: Some(dir.path().to_path_buf()),
        },
    );
    let addr = serve(app).await;

    let (head, body) = get(addr, "/", "").await;
    assert!(head.starts_with("http/1.1 200"), "{head}");
    assert!(body.starts_with(b"<!doctype"));
    for header in [
        "cache-control: no-store",
        "x-content-type-options: nosniff",
        "x-frame-options: deny",
        "referrer-policy: no-referrer",
        "frame-ancestors 'none'",
        // Nothing inline runs, not even what the served page holds.
        "default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; ",
    ] {
        assert!(head.contains(header), "{header}: {head}");
    }
    assert!(
        !head.contains(" 'unsafe-eval'")
            && !head.contains("script-src 'self' 'unsafe-inline'")
            && !head.contains("'sha256-")
    );

    let (head, body) = get(addr, "/assets/app-Ab12_cd9.js", "Accept-Encoding: gzip\r\n").await;
    assert!(
        head.contains("cache-control: public, max-age=31536000, immutable"),
        "{head}"
    );
    assert!(head.contains("content-encoding: gzip"), "{head}");
    assert!(body.len() < 500, "{}", body.len());
    let (head, _) = get(addr, "/assets/app-Ab12_cd9.js", "Accept-Encoding: br\r\n").await;
    assert!(head.contains("content-encoding: br"), "{head}");

    let (head, _) = get(addr, "/assets/missing-Ab12_cd9.js", "").await;
    assert!(
        head.starts_with("http/1.1 404") && head.contains("no-store"),
        "{head}"
    );
    let (head, _) = get(addr, "/../Cargo.toml", "").await;
    assert!(!head.starts_with("http/1.1 200"), "{head}");

    let (head, body) = get(addr, "/healthz", "").await;
    assert!(head.starts_with("http/1.1 200"), "{head}");
    assert_eq!(body, b"ok");
    assert!(head.contains("x-content-type-options: nosniff"), "{head}");
}

#[tokio::test]
async fn repeated_wrong_tokens_are_answered_ever_more_slowly() {
    let addr = start().await;
    let started = Instant::now();
    for attempt in 1..=5 {
        let mut ws = connect(addr).await;
        say(&mut ws, &hello(VERSION, "guess")).await;
        assert!(matches!(
            hear(&mut ws).await,
            Some(ServerFrame::Rejected { .. })
        ));
        if attempt == 3 {
            assert!(
                started.elapsed() < Duration::from_millis(500),
                "the first are free"
            );
        }
    }
    // Half a second before the fourth, a second before the fifth.
    assert!(started.elapsed() >= Duration::from_millis(1400));
}

#[tokio::test]
async fn a_socket_that_drops_closes_its_database_sessions() {
    let driver = test_support::GeneratedDriver::new(10, 4);
    let use_cases = use_cases(Arc::new(driver.clone()));
    let profile = domain::ConnectionProfile::new("g", domain::DriverKind::new("generated"), "h");
    let id = profile.id;
    use_cases
        .save_connection
        .execute(profile, None)
        .await
        .expect("save");
    let app = router(
        use_cases,
        ServerConfig {
            keys: Default::default(),
            token: SecretString::from(TOKEN),
            static_dir: None,
        },
    );
    let addr = serve(app).await;
    let mut ws = connect(addr).await;
    say(&mut ws, &hello(VERSION, TOKEN)).await;
    assert!(matches!(hear(&mut ws).await, Some(ServerFrame::Welcome(_))));
    say(
        &mut ws,
        &ClientFrame::Command(Box::new(Command::Connect(id))),
    )
    .await;
    assert!(matches!(hear(&mut ws).await, Some(ServerFrame::Event(_))));
    assert_eq!(driver.open_sessions(), 1);
    // No goodbye: the connection is just gone.
    drop(ws);
    for _ in 0..500 {
        if driver.open_sessions() == 0 {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("the session is still open");
}

// ---- before the Hello, by hand -----------------------------------------------------------------

use tokio::net::TcpStream;

/// Upgrades a plain connection to a WebSocket; the head of the answer.
async fn raw(addr: SocketAddr) -> (TcpStream, String) {
    let mut stream = TcpStream::connect(addr).await.expect("connect");
    let request = format!(
        "GET /ws HTTP/1.1\r\nHost: {addr}\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n\
         Sec-WebSocket-Version: 13\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n"
    );
    stream.write_all(request.as_bytes()).await.expect("send");
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        head.push(stream.read_u8().await.expect("an answer"));
    }
    (stream, String::from_utf8_lossy(&head).to_ascii_lowercase())
}

/// A client's frame: `first` is FIN and opcode. The mask is zero, which leaves the payload as is.
fn frame(first: u8, payload: &[u8]) -> Vec<u8> {
    let mut out = vec![first];
    if payload.len() < 126 {
        out.push(0x80 | u8::try_from(payload.len()).expect("short"));
    } else if let Ok(length) = u16::try_from(payload.len()) {
        out.push(0x80 | 126);
        out.extend(length.to_be_bytes());
    } else {
        out.push(0x80 | 127);
        out.extend((payload.len() as u64).to_be_bytes());
    }
    out.extend([0; 4]);
    out.extend(payload);
    out
}

fn hello_text() -> String {
    protocol::encode(&hello(VERSION, TOKEN)).expect("encode")
}

/// Everything the server sends until it ends the connection, which it must do soon.
async fn until_closed(stream: &mut TcpStream) -> String {
    let mut heard = Vec::new();
    let ended = tokio::time::timeout(Duration::from_secs(5), async {
        let mut buffer = [0; 4096];
        // An error is an end too: what was not read may reset the connection.
        while let Ok(n @ 1..) = stream.read(&mut buffer).await {
            heard.extend_from_slice(&buffer[..n]);
        }
    })
    .await;
    assert!(ended.is_ok(), "the connection is still open");
    String::from_utf8_lossy(&heard).into_owned()
}

/// The next frame of the server, which is not masked.
async fn server_frame(stream: &mut TcpStream) -> String {
    let read = async {
        let _ = stream.read_u8().await.expect("first");
        let length = match stream.read_u8().await.expect("length") {
            126 => usize::from(stream.read_u16().await.expect("length")),
            127 => usize::try_from(stream.read_u64().await.expect("length")).expect("fits"),
            short => usize::from(short),
        };
        let mut payload = vec![0; length];
        stream.read_exact(&mut payload).await.expect("payload");
        String::from_utf8_lossy(&payload).into_owned()
    };
    tokio::time::timeout(Duration::from_secs(5), read)
        .await
        .expect("a frame")
}

#[tokio::test]
async fn before_the_hello_only_one_small_frame_is_taken() {
    let addr = start().await;
    // A frame that says it is large is refused from its header: nothing else is sent.
    for head in [
        vec![0x81, 0x80 | 126, 0x40, 0x01],
        vec![0x81, 0xff, 0, 0, 0, 0, 0x04, 0, 0, 0],
    ] {
        let (mut stream, answer) = raw(addr).await;
        assert!(answer.starts_with("http/1.1 101"), "{answer}");
        stream.write_all(&head).await.expect("send");
        let heard = until_closed(&mut stream).await;
        assert!(heard.contains("too large"), "{heard}");
    }
    // A Hello in several frames, or with something before it, is not accepted.
    for bytes in [
        frame(0x01, hello_text().as_bytes()),
        [frame(0x89, b"ping"), frame(0x81, hello_text().as_bytes())].concat(),
    ] {
        let (mut stream, _) = raw(addr).await;
        stream.write_all(&bytes).await.expect("send");
        let heard = until_closed(&mut stream).await;
        assert!(!heard.contains("Welcome"), "{heard}");
    }
}

#[tokio::test]
async fn after_the_hello_large_messages_pass_even_when_sent_with_it() {
    let addr = start().await;
    let (mut stream, _) = raw(addr).await;
    let command = ClientFrame::Command(Box::new(Command::SaveScript {
        destination: "nowhere".into(),
        folder: String::new(),
        name: "q".into(),
        text: "x".repeat(1024 * 1024),
    }));
    let command = protocol::encode(&command).expect("encode");
    // One write: what follows the Hello is not lost with the small limit.
    let both = [
        frame(0x81, hello_text().as_bytes()),
        frame(0x81, command.as_bytes()),
    ]
    .concat();
    stream.write_all(&both).await.expect("send");
    assert!(server_frame(&mut stream).await.contains("Welcome"));
    assert!(server_frame(&mut stream).await.contains("ScriptSaved"));
}

#[tokio::test]
async fn only_so_many_connections_may_wait_to_say_hello() {
    let addr = start().await;
    let mut waiting = Vec::new();
    // Served without connection addresses, so all of these count as one address.
    for _ in 0..16 {
        let (stream, answer) = raw(addr).await;
        assert!(answer.starts_with("http/1.1 101"), "{answer}");
        waiting.push(stream);
    }
    let (_, answer) = raw(addr).await;
    assert!(answer.starts_with("http/1.1 503"), "{answer}");

    // One that says Hello stops waiting.
    let mut known = waiting.pop().expect("one");
    known
        .write_all(&frame(0x81, hello_text().as_bytes()))
        .await
        .expect("send");
    assert!(server_frame(&mut known).await.contains("Welcome"));
    let (another, answer) = raw(addr).await;
    assert!(answer.starts_with("http/1.1 101"), "{answer}");
    let (_, answer) = raw(addr).await;
    assert!(answer.starts_with("http/1.1 503"), "{answer}");

    // And so does one that goes away.
    drop(another);
    for _ in 0..500 {
        if raw(addr).await.1.starts_with("http/1.1 101") {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("the place of a connection that left was not given back");
}
