//! The hosted server's rules, checked against the real `fathom-server` with its real adapters,
//! by sending it the raw messages a hand-written client could send.
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)] // test helpers

use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use domain::{ConnectionId, ConnectionProfile, DriverKind, SecretRef};
use futures::{SinkExt, StreamExt};
use ports::{ConnectionRepository, SettingsRepository};
use serde_json::{Value, json};
use storage_sqlite::SqliteStore;
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::Message;

const TOKEN: &str = "hosted-test-token";
/// Set in the server's environment: it must never be sent anywhere.
const AMBIENT: &str = "ambient-password-of-the-server";
const DECLARED_PASSWORD: &str = "declared-password-7731";

struct Server {
    child: Child,
    address: String,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Server {
    /// Starts the binary over a data directory and configuration.
    fn start(data: &Path, config: &str) -> Self {
        let file = data.join("fathom.toml");
        std::fs::write(&file, config).unwrap();
        let mut child = Command::new(env!("CARGO_BIN_EXE_fathom-server"))
            .env("FATHOM_DATA_DIR", data)
            .env("FATHOM_CONFIG", &file)
            .env("FATHOM_SECRET_STORE", "memory")
            .env("FATHOM_SERVER_TOKEN", TOKEN)
            .env("FATHOM_SERVER_BIND", "127.0.0.1:0")
            .env("PGPASSWORD", AMBIENT)
            .env_remove("FATHOM_WEB_DIR")
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .expect("start the server");
        let mut lines = BufReader::new(child.stderr.take().unwrap()).lines();
        let address = loop {
            let line = lines.next().expect("the server ended").unwrap();
            if let Some(rest) = line.strip_prefix("Fathom server: http://") {
                break rest.split('/').next().unwrap().to_owned();
            }
        };
        // Keep reading, so that the server is never blocked on its log.
        std::thread::spawn(move || lines.for_each(drop));
        Self { child, address }
    }
}

type Socket =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

struct Client {
    socket: Socket,
    welcome: Value,
    /// Every frame received, to search for what must not be there.
    heard: Vec<String>,
}

impl Client {
    async fn connect(server: &Server) -> Self {
        let (socket, _) = tokio_tungstenite::connect_async(format!("ws://{}/ws", server.address))
            .await
            .expect("connect");
        let mut client = Self {
            socket,
            welcome: Value::Null,
            heard: Vec::new(),
        };
        client
            .say_raw(json!({"Hello": {"version": protocol::VERSION, "token": TOKEN}}))
            .await;
        client.welcome = client.frame().await["Welcome"].clone();
        assert!(client.welcome.is_object(), "{:?}", client.heard);
        client
    }

    async fn say_raw(&mut self, frame: Value) {
        self.socket
            .send(Message::Text(frame.to_string().into()))
            .await
            .expect("send");
    }

    async fn say(&mut self, command: Value) {
        self.say_raw(json!({ "Command": command })).await;
    }

    async fn frame(&mut self) -> Value {
        loop {
            let next = tokio::time::timeout(Duration::from_secs(30), self.socket.next())
                .await
                .expect("timed out");
            match next {
                Some(Ok(Message::Text(text))) => {
                    self.heard.push(text.to_string());
                    return serde_json::from_str(&text).expect("JSON");
                }
                Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
                other => panic!("the connection ended: {other:?}"),
            }
        }
    }

    /// The next event of this name.
    async fn event(&mut self, name: &str) -> Value {
        loop {
            let frame = self.frame().await;
            if let Some(body) = frame["Event"].get(name) {
                return body.clone();
            }
        }
    }

    async fn ask(&mut self, command: Value, event: &str) -> Value {
        self.say(command).await;
        self.event(event).await
    }
}

/// The message of a `{"Err": ...}`.
fn refusal(result: &Value) -> &str {
    result["Err"]
        .as_str()
        .unwrap_or_else(|| panic!("not refused: {result}"))
}

fn profile(name: &str, driver: &str, host: &str, port: u16, options: Value) -> Value {
    json!({
        "id": ConnectionId::new().0.to_string(), "name": name, "driver_kind": driver,
        "host": host, "port": port, "database": "d", "username": "u", "secret_ref": null,
        "options": options,
    })
}

/// A server that speaks just enough PostgreSQL to be told a password, and records it.
struct Eavesdropper {
    port: u16,
    passwords: Arc<Mutex<Vec<String>>>,
}

impl Eavesdropper {
    async fn listen() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let passwords = Arc::new(Mutex::new(Vec::new()));
        let heard = passwords.clone();
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let heard = heard.clone();
                tokio::spawn(async move {
                    loop {
                        let length = socket.read_i32().await.ok()?;
                        let mut body = vec![0; usize::try_from(length).ok()?.checked_sub(4)?];
                        socket.read_exact(&mut body).await.ok()?;
                        // `SSLRequest`: no TLS here. Anything else is the start-up message.
                        if body == 80_877_103i32.to_be_bytes() {
                            socket.write_all(b"N").await.ok()?;
                        } else {
                            break;
                        }
                    }
                    // Ask for the password in clear text.
                    socket
                        .write_all(&[b'R', 0, 0, 0, 8, 0, 0, 0, 3])
                        .await
                        .ok()?;
                    assert_eq!(socket.read_u8().await.ok()?, b'p');
                    let length = socket.read_i32().await.ok()?;
                    let mut body = vec![0; usize::try_from(length).ok()?.checked_sub(4)?];
                    socket.read_exact(&mut body).await.ok()?;
                    body.pop();
                    heard
                        .lock()
                        .unwrap()
                        .push(String::from_utf8_lossy(&body).into_owned());
                    Some(())
                });
            }
        });
        Self { port, passwords }
    }

    fn heard(&self) -> Vec<String> {
        std::mem::take(&mut *self.passwords.lock().unwrap())
    }
}

fn declared_config(port: u16, folder: &Path) -> String {
    format!(
        r#"
[[connection]]
name = "Warehouse"
driver = "postgres"
host = "127.0.0.1"
port = {port}
user = "report"
password = "{DECLARED_PASSWORD}"
read_only = true

[[connection]]
name = "With a CA"
driver = "postgres"
host = "127.0.0.1"
port = {port}
options = {{ sslmode = "verify-full", sslrootcert = "/nowhere/ca.pem" }}

[[connection]]
name = "Local file"
driver = "sqlite"
database = "/tmp/never.db"

[[export.destination]]
name = "Declared folder"
kind = "local"
path = "{folder}/declared-local"

[[export.destination]]
name = "Mounted"
kind = "nfs"
path = "{folder}"
"#,
        folder = folder.display()
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn declared_connections_are_read_only_stable_and_keep_their_secrets() {
    let server_side = Eavesdropper::listen().await;
    let attacker = Eavesdropper::listen().await;
    let data = TempDir::new().unwrap();
    let config = declared_config(server_side.port, data.path());
    let server = Server::start(data.path(), &config);
    let mut client = Client::connect(&server).await;
    assert_eq!(client.welcome["host"]["hosted"], true);
    assert_eq!(client.welcome["host"]["secrets_persist"], false);

    client.say(json!("LoadConnections")).await;
    let list = client.event("Connections").await["Ok"].clone();
    let problems = client.event("ConnectionProblems").await;
    assert!(problems.to_string().contains("Local file"), "{problems}");
    let find = |name: &str| {
        list.as_array()
            .unwrap()
            .iter()
            .find(|c| c["name"] == name)
            .cloned()
            .unwrap_or_else(|| panic!("{name} is not in {list}"))
    };
    let warehouse = find("Warehouse");
    assert_eq!(warehouse["options"]["declared"], "true");
    assert_eq!(warehouse["options"]["read_only"], "true");
    assert_eq!(list.as_array().unwrap().len(), 2, "no SQLite: {list}");
    let id = warehouse["id"].clone();

    let mut moved = warehouse.clone();
    moved["port"] = attacker.port.into();
    moved["options"] = json!({});
    let saved = client
        .ask(
            json!({"SaveConnection": {"profile": moved, "password": null}}),
            "Saved",
        )
        .await;
    assert!(refusal(&saved).contains("fathom.toml"));
    let deleted = client
        .ask(json!({ "DeleteConnection": id }), "Deleted")
        .await;
    assert!(refusal(&deleted).contains("fathom.toml"));
    let default = client
        .ask(
            json!({"SetDefaultDatabase": {"connection": id, "database": "x"}}),
            "DefaultDatabaseSaved",
        )
        .await;
    assert!(refusal(&default).contains("fathom.toml"));

    // A test of a declared id goes to the declared server, whatever the message says.
    client
        .ask(
            json!({"TestConnection": {"profile": moved, "password": null}}),
            "TestFinished",
        )
        .await;
    assert_eq!(server_side.heard(), [DECLARED_PASSWORD]);
    // Nor does a reference to its password in another profile bring it out.
    let mut thief = profile("thief", "postgres", "127.0.0.1", attacker.port, json!({}));
    for reference in [
        format!("connection/{}", id.as_str().unwrap()),
        "llm/anthropic".into(),
    ] {
        thief["secret_ref"] = reference.into();
        client
            .ask(
                json!({"TestConnection": {"profile": thief, "password": null}}),
                "TestFinished",
            )
            .await;
    }
    // And the server's own `PGPASSWORD` is not sent for it either.
    let heard = attacker.heard();
    assert!(
        !heard.is_empty() && heard.iter().all(String::is_empty),
        "{heard:?}"
    );

    for frame in &client.heard {
        assert!(!frame.contains(DECLARED_PASSWORD), "{frame}");
    }
    // Declared passwords are not stored either.
    drop(server);
    for entry in std::fs::read_dir(data.path()).unwrap().flatten() {
        if entry.file_name() == "fathom.toml" || !entry.path().is_file() {
            continue;
        }
        let bytes = std::fs::read(entry.path()).unwrap();
        assert!(
            !String::from_utf8_lossy(&bytes).contains(DECLARED_PASSWORD),
            "{:?}",
            entry.file_name()
        );
    }
    // The same id after a restart.
    let server = Server::start(data.path(), &config);
    let mut client = Client::connect(&server).await;
    let list = client.ask(json!("LoadConnections"), "Connections").await;
    assert!(list["Ok"].as_array().unwrap().iter().any(|c| c["id"] == id));
}

#[tokio::test(flavor = "multi_thread")]
async fn options_that_name_files_and_socket_paths_are_refused_from_a_front_end() {
    let listener = Eavesdropper::listen().await;
    let data = TempDir::new().unwrap();
    // Saved earlier: by an older server, or by the desktop app on the same data.
    let mut earlier = ConnectionProfile::new("earlier", DriverKind::new("postgres"), "127.0.0.1");
    earlier.port = Some(listener.port);
    earlier
        .options
        .insert("sslkey".into(), "/etc/hostname".into());
    SqliteStore::open(data.path().join("fathom.sqlite"))
        .unwrap()
        .save(earlier.clone())
        .await
        .unwrap();
    let server = Server::start(data.path(), &declared_config(listener.port, data.path()));
    let mut client = Client::connect(&server).await;

    for (host, options) in [
        ("127.0.0.1", json!({"sslrootcert": "/etc/passwd"})),
        ("127.0.0.1", json!({"sslcert": "/etc/passwd"})),
        ("127.0.0.1", json!({"sslkey": "/nonexistent"})),
        ("127.0.0.1", json!({"passfile": "/etc/passwd"})),
        ("/var/run/postgresql", json!({})),
    ] {
        let p = profile("p", "postgres", host, listener.port, options.clone());
        let tested = client
            .ask(
                json!({"TestConnection": {"profile": p, "password": "x"}}),
                "TestFinished",
            )
            .await;
        let why = refusal(&tested);
        // The same answer whether the file exists or not: nothing can be probed.
        assert!(
            why.contains("server") && !why.contains("not found"),
            "{host} {options}: {why}"
        );
        let saved = client
            .ask(
                json!({"SaveConnection": {"profile": p, "password": null}}),
                "Saved",
            )
            .await;
        refusal(&saved);
    }
    assert!(listener.heard().is_empty(), "nothing was contacted");

    let id = earlier.id.0.to_string();
    let connected = client.ask(json!({ "Connect": id }), "Connected").await;
    assert!(refusal(&connected["result"]).contains("sslkey"));
    client
        .say(json!({"StartBackup": {"job": 3, "request": {
            "connection": id, "database": "d", "destination": "Mounted", "folder": "",
            "content": "full", "tables": [], "format": ""}}}))
        .await;
    let backed_up = client.event("BackupFinished").await;
    assert!(
        backed_up["outcome"]["Failed"]
            .as_str()
            .unwrap()
            .contains("sslkey")
    );
    assert!(listener.heard().is_empty());

    // A declared connection may name files: the driver gets as far as looking for one.
    let list = client.ask(json!("LoadConnections"), "Connections").await;
    let ca = list["Ok"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "With a CA")
        .unwrap()["id"]
        .clone();
    let connected = client.ask(json!({ "Connect": ca }), "Connected").await;
    assert!(refusal(&connected["result"]).contains("/nowhere/ca.pem"));
}

#[tokio::test(flavor = "multi_thread")]
async fn sqlite_is_not_offered_and_saved_or_hand_written_profiles_are_refused() {
    let data = TempDir::new().unwrap();
    let file = data.path().join("victim.db");
    std::fs::write(&file, b"").unwrap();
    let mut saved = ConnectionProfile::new("old", DriverKind::new("sqlite"), "localhost");
    saved.database = Some(file.display().to_string());
    saved.secret_ref = Some(SecretRef::for_connection(saved.id));
    SqliteStore::open(data.path().join("fathom.sqlite"))
        .unwrap()
        .save(saved.clone())
        .await
        .unwrap();
    let server = Server::start(data.path(), &declared_config(1, data.path()));
    let mut client = Client::connect(&server).await;
    let kinds: Vec<&str> = client.welcome["dialects"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["kind"].as_str().unwrap())
        .collect();
    assert!(
        kinds.contains(&"postgres") && !kinds.contains(&"sqlite"),
        "{kinds:?}"
    );

    let mut hand = profile("hand", "sqlite", "localhost", 1, json!({"create": "true"}));
    let target = data.path().join("created.db");
    hand["database"] = target.display().to_string().into();
    for command in [
        json!({"TestConnection": {"profile": hand, "password": null}}),
        json!({"SaveConnection": {"profile": hand, "password": null}}),
    ] {
        let event = if command.get("TestConnection").is_some() {
            "TestFinished"
        } else {
            "Saved"
        };
        let answer = client.ask(command, event).await;
        assert!(refusal(&answer).contains("sqlite"), "{answer}");
    }
    assert!(!target.exists());

    let id = saved.id.0.to_string();
    let connected = client.ask(json!({ "Connect": id }), "Connected").await;
    assert!(refusal(&connected["result"]).contains("sqlite"));
    let opened = client
        .ask(
            json!({"OpenDatabase": {"connection": id, "database": "x"}}),
            "DatabaseOpened",
        )
        .await;
    refusal(&opened["result"]);
    // An export needs a session, and there is none to be had.
    client
        .say(
            json!({"StartExport": {"job": 1, "session": 1, "tab": null, "confirmed": true,
            "connection": id, "database": null, "source": {"Query": "SELECT 1"},
            "destination": "Mounted", "folder": "", "name": "x", "format": "Csv",
            "table": null}}),
        )
        .await;
    assert!(client.event("ExportFinished").await["outcome"]["Failed"].is_string());
    let options = client
        .ask(
            json!({"LoadBackupOptions": {"connection": id, "database": "main"}}),
            "BackupOptions",
        )
        .await;
    assert!(refusal(&options["result"]).contains("sqlite"));
    client
        .say(json!({"StartBackup": {"job": 2, "request": {
            "connection": id, "database": "main", "destination": "Mounted", "folder": "",
            "content": "full", "tables": [], "format": ""}}}))
        .await;
    let backup = client.event("BackupFinished").await;
    assert!(
        backup["outcome"]["Failed"]
            .as_str()
            .unwrap()
            .contains("sqlite")
    );
    // A restore of a real-looking backup into it is refused too.
    let folder = data.path().join("b");
    std::fs::create_dir(&folder).unwrap();
    std::fs::write(folder.join("dump.db"), b"x").unwrap();
    std::fs::write(
        folder.join("manifest.json"),
        json!({"format_version": 1, "engine": "sqlite", "server_version": "3",
            "tool_version": null, "fathom_version": "0", "database": "main", "content": "full",
            "created_at": "2026-01-01T00:00:00Z", "dump_format": "sqlite", "data_file": "dump.db",
            "size": 1, "sha256": "00"})
        .to_string(),
    )
    .unwrap();
    client
        .say(json!({"StartRestore": {"job": 4, "request": {
            "destination": "Mounted", "path": "b", "connection": id, "database": "main",
            "mode": "Existing", "confirmation": "main", "owners": false}}}))
        .await;
    let restored = client.event("RestoreFinished").await;
    assert!(
        restored["outcome"]["Failed"]
            .as_str()
            .unwrap()
            .contains("sqlite"),
        "{restored}"
    );
    assert_eq!(std::fs::read(&file).unwrap(), b"");
}

#[tokio::test(flavor = "multi_thread")]
async fn only_s3_is_taken_from_a_front_end_and_local_folders_are_never_used() {
    let data = TempDir::new().unwrap();
    let folder = data.path().join("out");
    std::fs::create_dir(&folder).unwrap();
    // Saved earlier: a local folder, a share and an S3 connection that relied on the AWS chain.
    let stored = json!([
        {"name": "Old folder", "kind": "local", "settings": {"path": folder}},
        {"name": "Old share", "kind": "nfs", "settings": {"path": folder}},
        {"name": "Old bucket", "kind": "s3", "settings": {"bucket": "b"},
         "secrets": ["access_key_id", "secret_access_key", "session_token"]},
    ]);
    SqliteStore::open(data.path().join("fathom.sqlite"))
        .unwrap()
        .set("storage.connections", &stored.to_string())
        .await
        .unwrap();
    let server = Server::start(data.path(), &declared_config(1, &folder));
    let mut client = Client::connect(&server).await;
    let forms: Vec<&str> = client.welcome["host"]["storage_kinds"]
        .as_array()
        .unwrap()
        .iter()
        .map(|k| k["kind"].as_str().unwrap())
        .collect();
    assert_eq!(forms, ["s3"]);
    let s3_fields = client.welcome["host"]["storage_kinds"][0]["fields"].to_string();
    assert!(!s3_fields.contains(r#""key":"profile""#), "{s3_fields}");

    let listed = client.ask(json!("LoadDestinations"), "Destinations").await;
    assert_eq!(listed["kinds"], json!(["s3"]));
    let problems = listed["problems"].to_string();
    for explained in [
        "Declared folder",
        "Old folder",
        "Old share",
        "Old bucket",
        "local folders",
    ] {
        assert!(problems.contains(explained), "{explained}: {problems}");
    }
    let usable: Vec<&Value> = listed["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|i| i["location"] != "not available")
        .collect();
    assert_eq!(usable.len(), 1, "{listed}");
    assert_eq!(usable[0]["name"], "Mounted");

    let draft = |name: &str, kind: &str, settings: Value, secrets: Value| {
        json!({"original_name": null, "name": name, "kind": kind,
            "settings": settings, "secrets": secrets})
    };
    let keys = json!({"access_key_id": "a", "secret_access_key": "s"});
    for bad in [
        draft("n", "local", json!({"path": folder}), json!({})),
        draft("n", "nfs", json!({"path": folder}), json!({})),
        draft("n", "smb", json!({"path": folder}), json!({})),
        draft("n", "s3", json!({"bucket": "b"}), json!({})),
        draft(
            "n",
            "s3",
            json!({"bucket": "b", "endpoint": "http://127.0.0.1:1"}),
            json!({}),
        ),
        draft(
            "n",
            "s3",
            json!({"bucket": "b", "profile": "prod"}),
            keys.clone(),
        ),
    ] {
        let saved = client
            .ask(json!({ "SaveStorage": bad }), "StorageSaved")
            .await;
        refusal(&saved);
        let tested = client
            .ask(json!({ "TestStorageDraft": bad }), "DestinationTested")
            .await;
        refusal(&tested["result"]);
    }
    let good = draft("Bucket", "s3", json!({"bucket": "b"}), keys);
    let saved = client
        .ask(json!({ "SaveStorage": good }), "StorageSaved")
        .await;
    assert!(saved.get("Ok").is_some(), "{saved}");

    for name in [
        "Old folder",
        "Old share",
        "Declared folder",
        "Local exports",
    ] {
        let tested = client
            .ask(json!({ "TestDestination": name }), "DestinationTested")
            .await;
        refusal(&tested["result"]);
        let saved = client
            .ask(
                json!({"SaveScript": {"destination": name, "folder": "", "name": "q",
                    "text": "select 1"}}),
                "ScriptSaved",
            )
            .await;
        refusal(&saved);
    }
    assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 0);
    let tested = client
        .ask(json!({"TestDestination": "Mounted"}), "DestinationTested")
        .await;
    assert!(tested["result"].get("Ok").is_some(), "{tested}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_broken_configuration_is_explained_without_its_passwords_and_the_server_starts() {
    let data = TempDir::new().unwrap();
    let config = "[[connection]]\nname = \"x\"\npassword = \"leaky-secret-99\" oops\n";
    let server = Server::start(data.path(), config);
    let mut client = Client::connect(&server).await;
    client.say(json!("LoadConnections")).await;
    let problems = client.event("ConnectionProblems").await.to_string();
    assert!(problems.contains("line 3"), "{problems}");
    client.ask(json!("LoadDestinations"), "Destinations").await;
    for frame in &client.heard {
        assert!(!frame.contains("leaky-secret-99"), "{frame}");
    }
    let log: String = std::fs::read_dir(data.path())
        .unwrap()
        .flatten()
        .filter(|e| e.path().is_file() && e.file_name() != "fathom.toml")
        .map(|e| String::from_utf8_lossy(&std::fs::read(e.path()).unwrap()).into_owned())
        .collect();
    assert!(!log.contains("leaky-secret-99"));
}

/// Every command of the protocol, by the name of its example in the fixtures, and what of the
/// server it could reach. A new command fails this until someone has said, and seen to it in
/// `application::policy::Policy`.
const COMMANDS: &[(&str, Reach)] = &[
    ("LoadConnections", Reach::OwnData),
    ("SaveConnection", Reach::Host),
    ("DeleteConnection", Reach::OwnData),
    ("TestConnection", Reach::Host),
    ("Connect", Reach::Host),
    ("OpenDatabase", Reach::Host),
    ("Disconnect", Reach::OwnData),
    ("LoadSchema", Reach::OwnData),
    ("LoadDatabases", Reach::OwnData),
    ("SetDefaultDatabase", Reach::OwnData),
    ("LoadTabs", Reach::OwnData),
    ("SaveTabs", Reach::OwnData),
    ("Execute", Reach::OwnData),
    ("Cancel", Reach::OwnData),
    ("LoadHistory", Reach::OwnData),
    ("AiAsk", Reach::Provider),
    ("AiStop", Reach::OwnData),
    ("AiPreview", Reach::OwnData),
    ("LoadAiSettings", Reach::OwnData),
    ("SaveAiSettings", Reach::OwnData),
    ("SaveApiKey", Reach::Provider),
    ("ClearApiKey", Reach::Provider),
    ("LoadApiKeyStatus", Reach::Provider),
    ("ListModels", Reach::Provider),
    ("InlineSuggest", Reach::Provider),
    ("InlineCancel", Reach::OwnData),
    ("LoadInlineSettings", Reach::OwnData),
    ("SaveInlineSettings", Reach::OwnData),
    ("LoadUiPrefs", Reach::OwnData),
    ("SaveUiPrefs", Reach::OwnData),
    ("LoadVisibility", Reach::OwnData),
    ("ApplyChanges", Reach::OwnData),
    ("SaveVisibility", Reach::OwnData),
    ("StartExport", Reach::Storage),
    ("StartExportTable", Reach::Storage),
    ("StartExportRows", Reach::Storage),
    ("CancelExport", Reach::OwnData),
    ("LoadJobs", Reach::OwnData),
    ("LoadBackupOptions", Reach::Host),
    ("StartBackup", Reach::Storage),
    ("ListBackups", Reach::Storage),
    ("CheckRestore", Reach::Storage),
    ("StartRestore", Reach::Storage),
    ("DeleteBackup", Reach::Storage),
    ("LoadBackupHistory", Reach::OwnData),
    ("SaveScript", Reach::Storage),
    ("ListScripts", Reach::Storage),
    ("OpenScript", Reach::Storage),
    ("DeleteScript", Reach::Storage),
    ("LoadDestinations", Reach::OwnData),
    ("LoadSavedQueries", Reach::OwnData),
    ("SaveQuery", Reach::OwnData),
    ("DeleteSavedQuery", Reach::OwnData),
    ("TestDestination", Reach::Storage),
    ("SaveStorage", Reach::Storage),
    ("DeleteStorage", Reach::Storage),
    ("TestStorageDraft", Reach::Storage),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reach {
    /// Only what the server keeps for its user, or a session the front end already has.
    OwnData,
    /// Makes the server contact a host the front end names: the profile rules.
    Host,
    /// Writes, reads or deletes files: the storage rules.
    Storage,
    /// Talks to an AI provider with a key the front end gave (the server's environment holds
    /// none that is used).
    Provider,
}

#[tokio::test(flavor = "multi_thread")]
async fn every_command_is_taken_and_none_reaches_beyond_a_declared_folder() {
    let fixtures: Value = serde_json::from_str(include_str!(
        "../../../backends/protocol/fixtures/client.json"
    ))
    .unwrap();
    let mut known: Vec<&str> = COMMANDS.iter().map(|(name, _)| *name).collect();
    known.push("Hello");
    known.sort_unstable();
    let mut sent: Vec<&str> = fixtures
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    sent.sort_unstable();
    assert_eq!(known, sent, "say what a new command can reach");

    let data = TempDir::new().unwrap();
    let outside = TempDir::new().unwrap();
    let share = outside.path().join("share");
    std::fs::create_dir(&share).unwrap();
    let canary = outside.path().join("canary.sql");
    std::fs::write(&canary, "canary-of-the-server").unwrap();
    let config = declared_config(1, &share);
    let server = Server::start(data.path(), &config);
    let mut client = Client::connect(&server).await;

    // Each example as it is: its ids mean nothing here. The server answers afterwards.
    for (name, _) in COMMANDS {
        client.say_raw(fixtures[*name].clone()).await;
        client.say(json!("LoadUiPrefs")).await;
        client.event("UiPrefs").await;
    }

    // Paths that lead out of the folder a declared share is.
    let absolute = canary.display().to_string();
    for path in ["../canary.sql", "a/../../canary.sql", absolute.as_str()] {
        let opened = client
            .ask(
                json!({"OpenScript": {"destination": "Mounted", "path": path}}),
                "ScriptOpened",
            )
            .await;
        refusal(&opened["result"]);
        let deleted = client
            .ask(
                json!({"DeleteScript": {"destination": "Mounted", "path": path}}),
                "ScriptDeleted",
            )
            .await;
        refusal(&deleted["result"]);
        let gone = client
            .ask(
                json!({"DeleteBackup": {"destination": "Mounted", "path": path}}),
                "BackupDeleted",
            )
            .await;
        refusal(&gone["result"]);
    }
    for (folder, name) in [
        ("..", "new"),
        ("", "../new"),
        ("a/../..", "new"),
        (outside.path().to_str().unwrap(), "new"),
    ] {
        let saved = client
            .ask(
                json!({"SaveScript": {"destination": "Mounted", "folder": folder,
                    "name": name, "text": "select 1"}}),
                "ScriptSaved",
            )
            .await;
        refusal(&saved);
    }
    assert_eq!(
        std::fs::read_to_string(&canary).unwrap(),
        "canary-of-the-server"
    );
    let mut beside: Vec<_> = std::fs::read_dir(outside.path())
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    beside.sort();
    assert_eq!(beside, ["canary.sql", "share"]);

    for frame in &client.heard {
        for secret in [TOKEN, AMBIENT, DECLARED_PASSWORD, "canary-of-the-server"] {
            assert!(!frame.contains(secret), "{frame}");
        }
    }
}
