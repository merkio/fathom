//! One whole journey through the real `fathom-desktop` binary, for every server engine: add a
//! server without naming a database, pick one of its databases, complete and run a query, edit
//! a row, export a table to a folder and to S3, back up, restore into a new database and check
//! the data. Input goes through gpui-kit's in-process driver, the window is on a virtual X
//! display of its own, and the servers are containers.
//!
//! Needs Docker or Podman, Xvfb and a Vulkan driver (Mesa's lavapipe will do):
//!
//! ```sh
//! cargo test -p desktop --features journey --test journey -- --test-threads=1
//! ```
//!
//! `FATHOM_JOURNEY_OUTPUT=<folder>` keeps a screenshot of a failed journey there (needs
//! ImageMagick's `import`). The user's display, data, keychain and documents are not touched.
#![cfg(feature = "journey")]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::Value;
use testcontainers_modules::testcontainers::core::{ExecCommand, IntoContainerPort, WaitFor};
use testcontainers_modules::testcontainers::runners::SyncRunner;
use testcontainers_modules::testcontainers::{Container, GenericImage, Image, ImageExt};

/// Secrets no real value would look like, so that any trace of them can be found.
const DB_PASSWORD: &str = "Pw-MARKER-journey-7f3a";
const S3_KEY: &str = "AKIAMARKERJOURNEY";
const S3_SECRET: &str = "S3-MARKER-journey-9c1d";

const WAIT: Duration = Duration::from_secs(90);

fn container_cli() -> String {
    std::env::var("FATHOM_TEST_CONTAINER_CLI").unwrap_or_else(|_| {
        let podman = std::env::var("DOCKER_HOST").is_ok_and(|h| h.contains("podman"));
        if podman { "podman" } else { "docker" }.to_owned()
    })
}

/// Runs a command in a container and returns what it printed.
fn exec<I: Image>(container: &Container<I>, command: &[&str]) -> String {
    let mut done = container
        .exec(ExecCommand::new(command.iter().copied()))
        .expect("exec");
    let mut out = String::new();
    done.stdout().read_to_string(&mut out).expect("stdout");
    let mut err = String::new();
    done.stderr().read_to_string(&mut err).expect("stderr");
    assert_eq!(
        done.exit_code().expect("exit code").unwrap_or(0),
        0,
        "{command:?}: {out}{err}"
    );
    out
}

/// Runs `command` in the container until it succeeds.
fn until_ready<I: Image>(container: &Container<I>, command: &[&str]) {
    let start = Instant::now();
    loop {
        let mut done = container
            .exec(ExecCommand::new(command.iter().copied()))
            .expect("exec");
        let mut sink = Vec::new();
        done.stdout().read_to_end(&mut sink).expect("stdout");
        if done.exit_code().expect("exit code") == Some(0) {
            return;
        }
        assert!(start.elapsed() < WAIT, "never ready: {command:?}");
        std::thread::sleep(Duration::from_millis(500));
    }
}

// ---- the virtual display and the application ------------------------------------------------

struct Display {
    xvfb: Child,
    name: String,
}

impl Display {
    fn start() -> Self {
        // Xvfb picks a free display number and writes it to the descriptor it is given: here
        // its standard output.
        let mut xvfb = Command::new("Xvfb")
            .args([
                "-displayfd",
                "1",
                "-screen",
                "0",
                "1280x800x24",
                "-nolisten",
                "tcp",
            ])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("Xvfb (install xvfb)");
        let mut number = String::new();
        BufReader::new(xvfb.stdout.take().expect("piped"))
            .read_line(&mut number)
            .expect("the display number");
        Self {
            xvfb,
            name: format!(":{}", number.trim()),
        }
    }
}

impl Drop for Display {
    fn drop(&mut self) {
        let _ = self.xvfb.kill();
        let _ = self.xvfb.wait();
    }
}

struct App {
    child: Child,
    driver: BufReader<UnixStream>,
    display: Display,
    work: tempfile::TempDir,
}

impl App {
    fn start(config: &str) -> Self {
        let display = Display::start();
        let work = tempfile::tempdir().expect("temporary folder");
        let dir = work.path();
        for sub in ["data", "runtime", "export"] {
            std::fs::create_dir(dir.join(sub)).expect("folder");
        }
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(dir.join("runtime"), std::fs::Permissions::from_mode(0o700))
                .expect("permissions");
        }
        std::fs::write(dir.join("data/fathom.toml"), config).expect("configuration");
        let socket = dir.join("driver.sock");
        let log = std::fs::File::create(dir.join("app.log")).expect("log");
        // `XDG_RUNTIME_DIR` also tells Podman where its socket is: the tools are given it back.
        let child = Command::new(env!("CARGO_BIN_EXE_fathom-desktop"))
            .env_remove("WAYLAND_DISPLAY")
            .env_remove("DBUS_SESSION_BUS_ADDRESS")
            .env("DISPLAY", &display.name)
            .env("XDG_RUNTIME_DIR", dir.join("runtime"))
            .env("FATHOM_DATA_DIR", dir.join("data"))
            .env("FATHOM_SECRET_STORE", "memory")
            .env("GPUI_KIT_DRIVER", format!("socket:{}", socket.display()))
            .env("GPUI_KIT_DRIVER_SIZE", "1280x800")
            .stdout(log.try_clone().expect("log"))
            .stderr(log)
            .spawn()
            .expect("fathom-desktop");
        let start = Instant::now();
        let stream = loop {
            if let Ok(stream) = UnixStream::connect(&socket) {
                break stream;
            }
            assert!(
                start.elapsed() < WAIT,
                "no driver: {}",
                std::fs::read_to_string(dir.join("app.log")).unwrap_or_default()
            );
            std::thread::sleep(Duration::from_millis(100));
        };
        stream.set_read_timeout(Some(WAIT)).expect("timeout");
        Self {
            child,
            driver: BufReader::new(stream),
            display,
            work,
        }
    }

    fn folder(&self) -> PathBuf {
        self.work.path().join("export")
    }

    fn send(&mut self, line: &str) -> Value {
        writeln!(self.driver.get_mut(), "{line}").expect("the driver listens");
        let mut reply = String::new();
        self.driver.read_line(&mut reply).expect("a reply");
        serde_json::from_str(&reply).unwrap_or_else(|e| panic!("`{line}`: {e}: {reply}"))
    }

    fn run(&mut self, line: &str) {
        let reply = self.send(line);
        if reply["ok"] != Value::Bool(true) {
            self.fail(&format!("`{line}`: {}", reply["error"]));
        }
    }

    fn found(&mut self, selector: &str) -> Vec<Value> {
        let reply = self.send(&format!("find {selector}"));
        reply["elements"]
            .as_array()
            .map(|all| {
                all.iter()
                    .filter(|e| e["visible"] == Value::Bool(true))
                    .cloned()
                    .collect()
            })
            .unwrap_or_default()
    }

    fn wait_until(&mut self, what: &str, mut done: impl FnMut(&mut Self) -> bool) {
        let start = Instant::now();
        while !done(self) {
            if start.elapsed() > WAIT {
                self.fail(&format!("waited for {what}"));
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    fn wait(&mut self, selector: &str) {
        self.wait_until(selector, |app| !app.found(selector).is_empty());
    }

    /// Waits for the element to be there, usable and no longer moving (dialogs slide in),
    /// then clicks it.
    fn click(&mut self, selector: &str) {
        let mut last = None;
        self.wait_until(selector, |app| {
            let at = app
                .found(selector)
                .into_iter()
                .find(|e| e["disabled"] != Value::Bool(true))
                .map(|e| e["bounds"].clone());
            let still = at.is_some() && at == last;
            last = at;
            still
        });
        self.run(&format!("click {selector}"));
    }

    /// Clicks what closes the dialog and waits until it has gone: until then it takes the
    /// pointer.
    fn close(&mut self, selector: &str) {
        self.click(selector);
        self.wait_until("the dialog to close", |app| {
            app.found("role:dialog").is_empty()
        });
    }

    /// Clicks a text box and replaces what it holds.
    fn fill(&mut self, selector: &str, text: &str) {
        self.click(selector);
        self.run("key secondary-a");
        self.run(&format!("type {text}"));
    }

    /// Picks `item` in the list the button `button` opens.
    fn choose(&mut self, button: &str, item: &str) {
        self.click(button);
        self.click(&format!("label:\"{item}\" role:menuitem"));
    }

    fn label_of(&mut self, id: &str) -> String {
        self.found(&format!("id:{id}"))
            .first()
            .and_then(|e| e["label"].as_str())
            .unwrap_or_default()
            .to_owned()
    }

    /// Waits for the status bar to say something starting with `start`.
    fn status(&mut self, start: &str) {
        self.wait_until(&format!("the status `{start}...`"), |app| {
            app.label_of("status-message").starts_with(start)
        });
    }

    fn fail(&mut self, why: &str) -> ! {
        let status = self.label_of("status-message");
        if let Some(out) = std::env::var_os("FATHOM_JOURNEY_OUTPUT") {
            let out = PathBuf::from(out);
            let _ = std::fs::create_dir_all(&out);
            let name = std::thread::current()
                .name()
                .unwrap_or("journey")
                .to_owned();
            let _ = Command::new("import")
                .env("DISPLAY", &self.display.name)
                .args(["-window", "root"])
                .arg(out.join(format!("{name}.png")))
                .status();
        }
        let log = std::fs::read_to_string(self.work.path().join("data/fathom.log"));
        panic!(
            "{why}\nstatus: {status}\napplication log:\n{}",
            log.unwrap_or_default()
        );
    }

    /// Quits through the driver and looks at everything left on disk for the secrets.
    fn quit_and_check_secrets(mut self) {
        let _ = writeln!(self.driver.get_mut(), "quit");
        let start = Instant::now();
        while self.child.try_wait().expect("child").is_none() {
            assert!(start.elapsed() < WAIT, "the application did not quit");
            std::thread::sleep(Duration::from_millis(100));
        }
        no_secrets_in(self.work.path());
    }
}

impl Drop for App {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn no_secrets_in(folder: &Path) {
    for entry in std::fs::read_dir(folder).expect("folder") {
        let entry = entry.expect("entry");
        let path = entry.path();
        if entry.file_type().expect("type").is_dir() {
            no_secrets_in(&path);
        } else if entry.file_type().expect("type").is_file() {
            let bytes = std::fs::read(&path).unwrap_or_default();
            for secret in [DB_PASSWORD, S3_SECRET, S3_KEY] {
                assert!(
                    !bytes.windows(secret.len()).any(|w| w == secret.as_bytes()),
                    "{} holds {secret}",
                    path.display()
                );
            }
        }
    }
}

// ---- the servers ------------------------------------------------------------------------------

struct S3 {
    _container: Container<GenericImage>,
    url: String,
    filer: u16,
}

impl S3 {
    fn start() -> Self {
        let container = GenericImage::new("chrislusf/seaweedfs", "latest")
            .with_exposed_port(8333.tcp())
            .with_exposed_port(8888.tcp())
            .with_wait_for(WaitFor::message_on_stderr("Start Seaweed S3 API Server"))
            .with_cmd(["server", "-s3", "-dir=/data"])
            .with_env_var("AWS_ACCESS_KEY_ID", S3_KEY)
            .with_env_var("AWS_SECRET_ACCESS_KEY", S3_SECRET)
            .with_startup_timeout(WAIT)
            .start()
            .expect("start SeaweedFS");
        let port = container.get_host_port_ipv4(8333).expect("port");
        let filer = container.get_host_port_ipv4(8888).expect("port");
        until_ready(
            &container,
            &[
                "sh",
                "-c",
                "echo s3.bucket.create -name fathom | weed shell",
            ],
        );
        Self {
            _container: container,
            url: format!("http://127.0.0.1:{port}"),
            filer,
        }
    }

    /// What is stored under `key`, read through the filer (which needs no signature).
    fn read(&self, key: &str) -> String {
        let mut stream = TcpStream::connect(("127.0.0.1", self.filer)).expect("filer");
        write!(
            stream,
            "GET /buckets/fathom/{key} HTTP/1.0\r\nHost: localhost\r\n\r\n"
        )
        .expect("request");
        let mut reply = String::new();
        stream.read_to_string(&mut reply).expect("reply");
        let (head, body) = reply.split_once("\r\n\r\n").expect("a response");
        assert!(head.contains("200"), "{key}: {head}");
        body.to_owned()
    }
}

/// Runs one statement against a database and returns what it printed.
type Query = Box<dyn Fn(&str, &str) -> String>;

/// What differs between the engines.
struct Server {
    driver: &'static str,
    port: u16,
    user: &'static str,
    /// `[backup.tools]` of the configuration file.
    tools: String,
    query: Query,
}

/// `program` run from the server's own image, as `[backup.tools]` would say it.
fn tool(image: &str, password_env: &str, program: &str) -> String {
    let cli = container_cli();
    // The window has a runtime folder of its own; Podman needs the user's.
    let runtime = match (cli.as_str(), std::env::var("XDG_RUNTIME_DIR")) {
        ("podman", Ok(dir)) => format!("\"env\", \"XDG_RUNTIME_DIR={dir}\", "),
        _ => String::new(),
    };
    format!(
        "[{runtime}\"{cli}\", \"run\", \"--rm\", \"-i\", \"--init\", \"--network=host\", \"-e\", \
         \"{password_env}\", \"{image}\", \"{program}\"]"
    )
}

const CUSTOMERS: &str = "(id int primary key, name varchar(50) not null, city varchar(50))";

fn postgres() -> Server {
    let image = "docker.io/library/postgres:18";
    let container = GenericImage::new("postgres", "18")
        .with_exposed_port(5432.tcp())
        .with_wait_for(WaitFor::message_on_stderr(
            "database system is ready to accept connections",
        ))
        .with_env_var("POSTGRES_PASSWORD", DB_PASSWORD)
        .with_startup_timeout(WAIT)
        .start()
        .expect("start PostgreSQL");
    let port = container.get_host_port_ipv4(5432).expect("port");
    // Over TCP, which the server only listens on once it has finished initialising.
    until_ready(
        &container,
        &["pg_isready", "-h", "127.0.0.1", "-U", "postgres"],
    );
    let tools = ["pg_dump", "pg_restore", "psql"]
        .map(|p| format!("{p} = {}", tool(image, "PGPASSWORD", p)))
        .join("\n");
    let query = move |database: &str, sql: &str| {
        exec(
            &container,
            &[
                "psql",
                "-U",
                "postgres",
                "-d",
                database,
                "-v",
                "ON_ERROR_STOP=1",
                "-Atc",
                sql,
            ],
        )
    };
    query("postgres", "CREATE DATABASE shop");
    query(
        "shop",
        &format!(
            "CREATE TABLE customers {CUSTOMERS}; INSERT INTO customers \
             SELECT g, 'customer ' || g, 'Riga' FROM generate_series(1, 50) g"
        ),
    );
    Server {
        driver: "postgres",
        port,
        user: "postgres",
        tools,
        query: Box::new(query),
    }
}

fn mysql() -> Server {
    let image = "docker.io/library/mysql:8.4";
    let container = GenericImage::new("mysql", "8.4")
        .with_exposed_port(3306.tcp())
        .with_wait_for(WaitFor::message_on_stderr("ready for connections"))
        .with_env_var("MYSQL_ROOT_PASSWORD", DB_PASSWORD)
        .with_startup_timeout(Duration::from_secs(180))
        .start()
        .expect("start MySQL");
    let port = container.get_host_port_ipv4(3306).expect("port");
    let password = format!("-p{DB_PASSWORD}");
    until_ready(
        &container,
        &[
            "mysql",
            "-h",
            "127.0.0.1",
            "-uroot",
            &password,
            "-e",
            "select 1",
        ],
    );
    let tools = ["mysqldump", "mysql"]
        .map(|p| format!("{p} = {}", tool(image, "MYSQL_PWD", p)))
        .join("\n");
    let query = move |database: &str, sql: &str| {
        exec(
            &container,
            &[
                "mysql", "-uroot", &password, "-N", "-B", database, "-e", sql,
            ],
        )
    };
    query("mysql", "CREATE DATABASE shop");
    query(
        "shop",
        &format!(
            "CREATE TABLE customers {CUSTOMERS}; INSERT INTO customers \
             WITH RECURSIVE g(g) AS (SELECT 1 UNION ALL SELECT g + 1 FROM g WHERE g < 50) \
             SELECT g, CONCAT('customer ', g), 'Riga' FROM g"
        ),
    );
    Server {
        driver: "mysql",
        port,
        user: "root",
        tools,
        query: Box::new(query),
    }
}

fn clickhouse() -> Server {
    let container = GenericImage::new("clickhouse/clickhouse-server", "latest")
        .with_exposed_port(8123.tcp())
        .with_env_var("CLICKHOUSE_USER", "admin")
        .with_env_var("CLICKHOUSE_PASSWORD", DB_PASSWORD)
        .with_env_var("CLICKHOUSE_DEFAULT_ACCESS_MANAGEMENT", "1")
        .with_startup_timeout(Duration::from_secs(180))
        .start()
        .expect("start ClickHouse");
    let port = container.get_host_port_ipv4(8123).expect("port");
    let client = [
        "clickhouse",
        "client",
        "--host",
        "127.0.0.1",
        "--user",
        "admin",
        "--password",
        DB_PASSWORD,
    ];
    until_ready(&container, &[&client[..], &["-q", "select 1"]].concat());
    let query = move |database: &str, sql: &str| {
        exec(
            &container,
            &[
                &client[..],
                &["--database", database, "--multiquery", "-q", sql],
            ]
            .concat(),
        )
    };
    query("default", "CREATE DATABASE shop");
    query(
        "shop",
        "CREATE TABLE customers (id UInt32, name String, city String) ENGINE = MergeTree \
         PRIMARY KEY id; INSERT INTO customers SELECT number + 1, \
         concat('customer ', toString(number + 1)), 'Riga' FROM numbers(50)",
    );
    Server {
        driver: "clickhouse",
        port,
        user: "admin",
        tools: String::new(),
        query: Box::new(query),
    }
}

// ---- the journey ------------------------------------------------------------------------------

fn journey(server: Server) {
    let s3 = S3::start();
    let mut app = App::start(&format!("[backup.tools]\n{}\n", server.tools));
    let shop_count = "SELECT count(*) FROM customers WHERE name = 'edited in the window'";

    // A server, with no database named.
    app.click("id:start-add");
    app.choose("id:engine", server.driver);
    app.fill("label:\"Instance name\"", "server");
    app.fill("label:Host", "127.0.0.1");
    app.fill("label:Port", &server.port.to_string());
    app.fill("label:Username", server.user);
    app.run("key tab");
    app.run(&format!("type {DB_PASSWORD}"));
    app.click("id:connect-and-choose");
    // Its databases are listed; all are kept in the explorer.
    app.wait("label:shop role:checkbox");
    app.close("label:\"Save visibility\"");

    // Switch to one of them.
    app.click("id:database");
    app.click("label:shop role:menuitem");
    app.wait("label:customers role:treeitem");

    // Complete a table name and run.
    app.fill("role:multilinetextinput", "SELECT * FROM custom");
    app.wait("id:completion");
    app.run("key tab");
    app.wait_until("the completed statement", |app| {
        app.found("role:multilinetextinput")
            .iter()
            .any(|e| e["value"].as_str().is_some_and(|v| v.contains("customers")))
    });
    app.run("key secondary-a");
    app.run("type SELECT * FROM customers ORDER BY id");
    app.run("key escape");
    app.run("key secondary-enter");
    app.wait_until("50 rows", |app| app.label_of("result-count") == "50");

    // Edit a row: nothing is written before the review is confirmed.
    app.wait("label:\"customer 2\"");
    app.run("click label:\"customer 2\" count=2");
    app.run("key secondary-a");
    app.run("type edited in the window");
    app.run("key enter");
    app.wait("id:review-changes");
    assert_eq!((server.query)("shop", shop_count).trim(), "0");
    app.click("id:review-changes");
    app.close("id:apply-changes");
    app.status("Applied 1 change");
    assert_eq!((server.query)("shop", shop_count).trim(), "1");

    // A folder and an S3 bucket to write to.
    let folder = app.folder();
    app.click("id:storage-connections");
    app.click("label:\"+ Add Local folder\"");
    app.fill("label:\"Connection name\"", "disk");
    app.fill("label:Folder", &folder.display().to_string());
    app.click("id:save-storage");
    app.wait("label:\"disk, Local folder\"");
    app.click("label:\"+ Add Amazon S3 / S3-compatible\"");
    app.fill("label:\"Connection name\"", "bucket");
    app.fill("label:Bucket", "fathom");
    app.fill("label:Region", "us-east-1");
    app.fill("label:\"Endpoint URL\"", &s3.url);
    app.fill("label:\"Access key ID\"", S3_KEY);
    app.fill("label:\"Secret access key\"", S3_SECRET);
    app.click("id:test-storage-form");
    app.wait("label:\"Connected: a probe file was written and removed.\"");
    app.click("id:save-storage");
    app.wait("label:\"bucket, Amazon S3\"");
    app.close("id:close-storage");

    // Export the table to both.
    for destination in ["disk (Local folder)", "bucket (Amazon S3)"] {
        app.run("click label:customers role:treeitem right");
        app.click("label:\"Export...\" role:menuitem");
        app.choose("id:export-destination", destination);
        app.close("label:\"Export table\" role:button");
        app.status("Exported 50 row(s)");
    }
    let file = std::fs::read_to_string(folder.join("customers.csv")).expect("the export");
    for text in [file, s3.read("customers.csv")] {
        assert_eq!(text.lines().count(), 51, "{text}");
        assert!(text.contains("2,edited in the window,Riga"), "{text}");
    }

    // Back up to the bucket.
    app.click("label:\"Actions for shop\"");
    app.click("label:\"Back up...\" role:menuitem");
    app.choose("id:backup-storage", "bucket (Amazon S3)");
    app.click("id:start-backup");
    app.status("Backed up `shop`");
    app.close("id:close-jobs");

    // Restore into a new database, which then shows in the explorer.
    app.click("label:\"Actions for server\"");
    app.click("label:\"Restore a backup...\" role:menuitem");
    app.choose("id:restore-storage", "bucket (Amazon S3)");
    app.click("id:backup-entry-0");
    app.fill("label:\"Database name\"", "shop_copy");
    app.click("id:review-restore");
    app.click("id:start-restore");
    app.status("Restored into `shop_copy`");
    if !app.found("id:close-jobs").is_empty() {
        app.close("id:close-jobs");
    }
    app.wait("label:shop_copy role:treeitem");
    assert_eq!((server.query)("shop_copy", shop_count).trim(), "1");
    assert_eq!(
        (server.query)("shop_copy", "SELECT count(*) FROM customers").trim(),
        "50"
    );

    app.quit_and_check_secrets();
}

#[test]
fn postgres_journey() {
    journey(postgres());
}

#[test]
fn mysql_journey() {
    journey(mysql());
}

#[test]
fn clickhouse_journey() {
    journey(clickhouse());
}
