# Fathom

[![CI](https://github.com/merkio/fathom/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/merkio/fathom/actions/workflows/ci.yml)
[![Coverage](https://codecov.io/gh/merkio/fathom/graph/badge.svg)](https://codecov.io/gh/merkio/fathom)
[![Dependencies](https://deps.rs/repo/github/merkio/fathom/status.svg)](https://deps.rs/repo/github/merkio/fathom)
[![Release](https://img.shields.io/github/v/release/merkio/fathom?include_prereleases&sort=semver)](https://github.com/merkio/fathom/releases)
[![License](https://img.shields.io/github/license/merkio/fathom)](LICENSE)
[![Rust edition](https://img.shields.io/badge/rust-edition%202024-orange?logo=rust)](https://doc.rust-lang.org/edition-guide/rust-2024/)
[![Last commit](https://img.shields.io/github/last-commit/merkio/fathom)](https://github.com/merkio/fathom/commits/main)

A database client written in Rust: a desktop app ([egui](https://github.com/emilk/egui), with a
second one on [GPUI](https://www.gpui.rs) being built) and a server with a web UI, with optional LLM assistance. It connects to PostgreSQL, MySQL/MariaDB, ClickHouse and SQLite. New databases and LLM providers plug in as separate crates.

> **Status:** under development. See `PROGRESS.md` for which milestones are done and what has
> been verified (and against what).

## Features

- Connection manager with passwords in the OS keychain, TLS options and per-connection read-only mode
- Schema browser, tabbed SQL editor with syntax highlighting and **offline, schema-aware
  [completion](#completion)**: fuzzy matching, joins from foreign keys, snippets, signature help and
  underlines under names that do not exist
- Virtualized result grid, cancel for long queries, query history
- **Exports of any size** (CSV, JSON, SQL, Parquet) of a query, ticked rows or whole tables, to a
  folder, S3 or a mounted share, with progress and cancel; `.sql` scripts on the same storage
- **AI assistant** (Anthropic, OpenAI and OpenAI-compatible servers, Ollama): natural language to SQL,
  explain, optimize, fix from an error, chat about the schema. Optional inline (ghost text) suggestions
- Generated SQL is classified (read / write / DDL), shown for review, and **never run automatically**

## Servers and databases

A connection is a server. The **Database** field is optional: it is only where the connection
starts (PostgreSQL falls back to the database named after the user, then `postgres`, then
`template1`).

- The explorer lists every database your credentials allow, empty ones included. **All databases**
  also shows system databases and ones you may not open. **Manage...** chooses which to show.
- The arrow beside a table unfolds it to its columns: name, type, whether it may be `NULL` and
  whether it is part of the primary key. Clicking the name opens the table in the editor.
- Each editor tab is in one database, picked next to the connection name. **Set as default** makes
  it the one the connection starts in. A statement only ever runs in the database its tab shows.
- PostgreSQL sees one database per session, so expanding a database (or switching a tab to it)
  opens another session; **Close** in the database's menu ends it. MySQL, MariaDB and ClickHouse
  read all databases from one session, and running `USE name` on its own switches the tab.
- Switching a tab drops its result; staged row edits are only dropped after you confirm.
- Tabs that hold text are kept per connection (in the local SQLite file, like the query history)
  and come back when you connect again.

## Completion

Completion works on the schema already loaded. It never touches the network or the database.

- **Matching:** exact, then prefix, then the starts of words (`usad` and `ua` find `user_address`,
  `oi` finds `orderItems`), then letters in order. The matched letters are highlighted.
- **Context:** tables after `FROM`; columns of what is in view, through subqueries, derived tables,
  common table expressions and `UNION` arms; `alias.`, `schema.` and `schema.table.`; column lists,
  types after a cast, targets of `ALTER`, `DROP`, `TRUNCATE` and `CREATE INDEX`.
- **Joins:** after `JOIN`, whole `table alias ON ...` lines from foreign keys, and lower down from
  shared key column names.
- **More:** `INSERT INTO t` offers every column with a `VALUES` skeleton; `sel`, `selw`, `selc`,
  `ins`, `upd`, `del` and `cte` are snippets; Ctrl+Space right after `*` or `t.*` replaces it with
  the columns. Inside a call the signature shows, with the current argument.
- While the schema loads you still get keywords, functions and the names in the statement.

**Keys.** The popup opens while you type a name and after a `.`, or on request with Ctrl+Space. It
does not open in strings, comments or numbers, or right after a word you have finished.

- **Tab** accepts the highlighted row.
- **Enter is a new line**, unless you asked for a suggestion: you moved the highlight with the
  arrows, or opened the popup with Ctrl+Space and have not typed since.
- **Esc** closes the popup (or signature, or snippet) and you keep typing.
- In a snippet, **Tab** and **Shift+Tab** step through the placeholders. A name that appears twice
  is filled in twice.

**Unknown names.** Tables, columns and aliases that do not exist, and ambiguous columns, are
underlined in the statement at the cursor; hover for close names. Fathom stays silent when it cannot
be sure: the schema is loading, the script creates the table or changes the search path, a
function's columns are unknown, or the construct is not understood. Temporary tables created in the
session are known; ones created some other way (a trigger, a procedure) are not.

**Layout** (top right) or the command palette turns off the table aliases and the underlines.

## Editing rows

Results of a plain `SELECT` from one table that has a primary key can be edited in the grid:

- Double-click a cell to change it (type `NULL` to set NULL). Primary key cells are read-only, because rows are identified by them.
- Tick rows and press **Delete rows** to mark them for deletion.
- Nothing touches the database until you press **Review & apply**, read the list of changes and confirm. The grid is then reloaded from the database.
- If you have a transaction open in the tab (`BEGIN`, or `autocommit` off), applying does not commit it: the changes become part of it, all or nothing behind a savepoint, and Fathom tells you they are not committed yet. Your `COMMIT` or `ROLLBACK` decides.
- **Refresh** above the grid repeats plain reads only. A statement that writes (such as `DELETE ... RETURNING`), or that Fathom cannot understand, is run again only when you press Run.

Edits run as parameterised `UPDATE`/`DELETE` statements keyed by the full primary key. On PostgreSQL, MySQL/MariaDB and SQLite the whole batch runs in one transaction (or behind a savepoint in yours) and is rolled back unless every change affected exactly one row. ClickHouse has no transactions: changes run one by one as mutations and a failure leaves the earlier ones applied (the review dialog says so). Read-only connections never allow edits. Joins, aliases, expressions, `DISTINCT`, grouping and views are not editable.

## Saved queries

**Ctrl+S** (or **Save** next to Run) keeps the query in the editor under a name. Saved queries are
listed at the bottom of the sidebar and in the command palette (`Ctrl+K`); opening one puts it in
its own tab on the connection it was written for (or the current one) and never runs it. A dot on
the tab marks unsaved changes, and Ctrl+S updates the saved query in place ("Save query as..." in
the palette makes a copy). Names are unique, ignoring case. They are stored in Fathom's local
SQLite file (the first release with saved queries upgrades that file in place; nothing is lost).

## Exporting

**Export...** (or `Ctrl+Shift+E`) writes a result to a new file in one of your *storage
destinations*: a local folder, Amazon S3 or an S3-compatible service, or an SMB/NFS share that
your operating system has mounted. Formats: CSV, JSON, SQL (`INSERT` statements, never run by
Fathom) and Parquet.

- **What:** every row of the query (it is run again, without the grid's row limit), rows you
  ticked, or whole tables: right-click a table in the explorer (**Export...**), or
  Ctrl+click several first; each table becomes its own file.
- **Any size:** rows are streamed from the database to the destination, so memory use does not
  grow with the export. There is no row cap unless `max_rows` is set in `fathom.toml`; a
  truncated export says so.
- **Jobs:** an export has a connection of its own, so your tabs stay usable. Close the dialog and
  it keeps running; the header shows how many run, with progress and **Cancel**. Four run at
  once, further ones wait. Closing the connection or quitting cancels them.
- **Files:** an existing file is never overwritten, and a file appears under its name only when it
  is complete. A failed or cancelled export leaves nothing.
- **The same data as the tab.** Exporting a query runs it again. If the tab's session may hold
  something a new connection would not have (`SET`, `search_path`, a role, `USE`, temporary
  tables, variables, an open transaction, a change of data, or a call of a function Fathom does
  not know), the export of a query or a table runs **in the tab's session**: other queries of
  that session wait until it is done, and the job says so. If that session has changed or was
  closed since the results were shown, run the query again first. On PostgreSQL an open
  transaction is protected by a savepoint, so a cancelled or failed export does not abort it.
- **A statement that writes is never run again** (`DELETE ... RETURNING`, `INSERT ... RETURNING`,
  data-modifying `WITH`): only the rows on screen can be exported. A statement Fathom cannot
  parse runs again only if you tick **Execute this statement again**. A `SELECT` that calls a
  function with side effects counts as a read and does run again.
- **Parquet** takes column types from the database. If a value does not fit its column (possible
  in SQLite, where a column may hold anything), the export fails and names the column and row;
  nothing is converted silently. CSV and JSON take any value.

## Backup and restore

**Back up...** (on a server or database in the explorer, or in the palette) saves one or more
databases to a storage connection. **Restore a backup...** lists what a storage holds, restores
it, or deletes it. **Backup history** shows what was made from this computer. Backups and
restores run as jobs with progress and **Cancel**, like exports.

| Engine | How | Contents and tables |
|---|---|---|
| PostgreSQL | `pg_dump` custom format (default) or plain SQL; `pg_restore` / `psql` | all three; chosen tables |
| MySQL, MariaDB | `mysqldump` / `mariadb-dump` (matching the server), consistent snapshot, routines, triggers, events, gzip | all three; chosen tables |
| SQLite | its own online backup, gzip | full only |
| ClickHouse | definitions plus data over HTTP in one gzipped archive, in dependency order | all three; chosen tables |

- **Where:** `<folder>/<connection>/<database>/<UTC time>/` holds the data file and a
  `manifest.json` written last (engine, versions, database, scope, size, SHA-256; no host names,
  user names or secrets). Without a manifest a backup is incomplete and is not listed. Any Fathom
  install can restore what it finds in storage.
- **Fathom does not encrypt backups.** Protect the storage (S3 can encrypt on the server).
- **Restoring runs the SQL in the backup** with the connection's rights: only restore backups you
  trust. A hostile dump cannot run programs on your machine (`psql` runs in restricted mode, the
  `mysql` clients in binary mode with the sandbox), but it can do anything the database user can.
- **Into what:** a new database (default), or an existing empty one. Overwriting one that holds
  something needs its name typed, which is checked against the server just before anything
  changes. The whole file's checksum is verified first. Read-only connections refuse restores
  (backups are allowed), and system databases are never restored into (on PostgreSQL this
  includes `postgres`). Sessions of the tabs on an overwritten database are closed and opened
  again; on PostgreSQL other users' sessions on it are disconnected.
- **A failed or cancelled restore** says what it left behind; Fathom deletes nothing by itself.
- **Data only** loads into an existing database that already has the tables. Its triggers and
  materialized views run while loading (PostgreSQL switches triggers off when a superuser
  restores the custom format).
- **Not included:** PostgreSQL roles and tablespaces (owners and privileges are not restored
  unless you tick the option), MySQL users and grants, ClickHouse users. Chosen tables come
  without the types and functions they use. ClickHouse has **no snapshot across tables**.

### Client tools

PostgreSQL and MySQL/MariaDB backups need the database's client tools, found on `PATH` or set
under `[backup.tools]` in `fathom.toml` (see [`fathom.example.toml`](fathom.example.toml)). A
tool may be a container command, so nothing has to be installed:

```toml
[backup.tools]
pg_dump = ["podman", "run", "--rm", "-i", "--init", "--network=host", "-e", "PGPASSWORD", "docker.io/library/postgres:18", "pg_dump"]
```

Use tools of the server's major version: `pg_dump` must not be older than the server, a dump
made or restored by a much newer tool may not load into an older server, and restoring a plain
SQL dump needs a `psql` with `\restrict` (13.22, 14.19, 15.14, 16.10, 17.6, 18 or later).

## SQL scripts on storage

**Save to storage** writes the editor's text as a new `.sql` file to a destination; **Open from
storage** lists the `.sql` files there (including subfolders) and opens one in a new tab. Opening
never runs it. Files up to 1 MiB can be opened. Deleting a file asks for confirmation.

Add destinations in the app: **Storage connections** (sidebar link or `Ctrl+K`) → **+ Add**, choose
Local folder, SMB, NFS or S3, fill in the form, **Test connection**, **Save**. Settings are kept in
Fathom's database; access keys and passwords go only to the OS keychain and are never shown again
(leave a secret field empty when editing to keep it). SMB and NFS shares must be mounted by your
operating system; Fathom writes to the mount folder. You can also declare destinations in
`fathom.toml` (below); those appear in the dialog as read-only. Deleting a storage connection
made in the app asks first and removes its saved keys; the files stored there are not touched.

### Declaring destinations in a file (`fathom.toml`, optional)

1. Copy [`fathom.example.toml`](fathom.example.toml) to `fathom.toml` in Fathom's data directory
   (Linux `~/.local/share/fathom`, macOS `~/Library/Application Support/fathom`, Windows
   `%APPDATA%\fathom\data`), or point `FATHOM_CONFIG` at it. The example documents every setting.
2. All adapters (`local`, `s3`, `smb`, `nfs`) are enabled by default. To turn some off, list the ones
   you want in `enabled`; the others are then unavailable, in the file and in the app.
3. Add one `[[export.destination]]` table per place you export to.
4. Credentials: write `{ env = "VAR" }` or `{ file = "/path" }` instead of the secret, or leave
   S3 keys out to use the standard AWS credential chain (environment variables, `~/.aws`, SSO, an
   instance role). Keys named `access_key_id`, `secret_access_key`, `session_token`, `password`
   and `token` are never logged or displayed.
5. Open **Storage connections** (command palette, `Ctrl+K`) and press **Test connection**.

A mistake in one destination never stops the app: that destination is skipped and the dialog
explains why. Without a file, exports go to a "Local exports" folder in your documents directory
(not on a server, see [What a server does not allow](#what-a-server-does-not-allow)).

| Kind | Needs | Notes |
|---|---|---|
| `local` | `path` | Created if missing |
| `s3` | `bucket`, optional `region`, `prefix`, `endpoint`, `profile`, `sse`, `sse_kms_key_id`, keys | See the permissions below; an `endpoint` switches to path-style addressing for MinIO, R2 and similar |
| `smb`, `nfs` | `path` (the mount point) | Mount the share with your OS first; Fathom refuses to write if it is not mounted |

### S3 permissions and encryption

| Permission | Needed for |
|---|---|
| `s3:PutObject`, `s3:GetObject` | Every write and opening a script |
| `s3:AbortMultipartUpload` | Files over 8 MiB (sent in parts): removing what a failed or cancelled upload left |
| `s3:ListBucket` | Browsing for scripts. Without it AWS answers "forbidden" instead of "not found"; writes still work, deletes of missing files are not reported |
| `s3:DeleteObject` | Deleting a script; "Test connection" also removes its probe with it |
| `kms:GenerateDataKey`, `kms:Decrypt` | Only with `sse = "aws:kms"` |

**Server-side encryption** (`sse`): `AES256` or `aws:kms` (with an optional `sse_kms_key_id`),
also in the S3 form. Fathom does not encrypt files itself.

Add a bucket **lifecycle rule** that aborts incomplete multipart uploads: Fathom aborts its own,
but cannot if the process is killed. "Never overwrite" relies on conditional writes
(`If-None-Match`), which AWS and SeaweedFS apply atomically. An S3-compatible service that ignores
the condition is still checked before writing, but two writers finishing at the same moment could
then replace each other. In folders, a killed process can leave a `.fathom-partial-*` file, which
is never listed and can be deleted.


## Keyboard shortcuts

Every action has a default shortcut and can be given your own in the `[keys]` table of
`fathom.toml` (the same file as the storage destinations; see
[`fathom.example.toml`](fathom.example.toml) for all action names, the default bindings and
examples):

```toml
[keys]
run_query = "F5"
save_query = ["Ctrl+S", "F2"]   # several combinations per action
export_data = "none"            # remove a shortcut
```

`Ctrl` means Control on Windows and Linux and Command on macOS. Open **Keyboard shortcuts** in the
command palette (`Ctrl+K`) to see what is in force, which shortcuts you changed, and any mistakes
in the table (unknown action, unknown key, two actions on one combination). Restart Fathom after
editing the file. Copy, paste and text-editing keys belong to your system.

## Privacy: what leaves your machine

| Feature | What is sent | Default |
|---|---|---|
| Database | Only to the database you configured | n/a |
| AI assistant | The SQL dialect, your schema (table and column names, types, keys; **no data**) and your text. "Show what is sent" displays the exact prompt | Used only when you click Ask |
| Result rows to the AI | At most 5 rows of the current result, **only if you tick the box for that request** (resets after each request) | Off |
| Inline suggestions | The text around your cursor and the pruned schema, after each pause in typing | **Off**; each connection can override |
| Passwords, API keys | Stored only in the OS keychain; never logged | n/a |

Ollama on `localhost` (the default) keeps everything on this machine. Logs never contain SQL text,
prompts, result data or secrets, and are scrubbed for secrets as a safety net.

## Build and run

Requires a recent stable Rust toolchain.

```sh
cargo run --release -p app
```

**Linux:** the window needs the X11/Wayland client libraries at runtime. On Debian/Ubuntu:
`sudo apt install libxkbcommon-x11-0 libgl1 libegl1`. Passwords use the Secret Service (GNOME
Keyring, KWallet); on machines without one the app keeps passwords **in memory only** and tells you.

**macOS / Windows:** build with the same command. These platforms have not been tested yet (see
*Verification* in `PROGRESS.md`); the release workflow and a CI job build them on GitHub.

### The GPUI desktop (`fathom-desktop`)

A second native front end, on [GPUI](https://www.gpui.rs) (the UI framework of the Zed editor)
with [gpui-kit](https://gpui-kit.com). It draws the same presenter as the egui app and has the
same features ([`docs/PARITY.md`](docs/PARITY.md)). It adds a menu bar, a start screen while
nothing is open, a settings dialog, remembers the window's place and size, and goes round the
panes with **F6** / **Shift+F6**. In its explorer the arrow beside a table (or **Right**) shows
the columns, and **Ctrl+click** or **Shift+Space** picks tables to export together.

```sh
cargo run --release -p desktop
```

It is not part of the default build (`cargo build`, `cargo test`); name it with `-p`, or use
`--workspace`. GPUI needs Rust 1.101 or newer (1.98 does not build it).

- **Linux** (Debian/Ubuntu), to build: `sudo apt install libxcb1-dev libxkbcommon-dev
  libxkbcommon-x11-dev libwayland-dev libfontconfig-dev libfreetype-dev`; to run:
  `libxkbcommon-x11-0 libxcb1 libwayland-client0 libvulkan1` and a Vulkan driver
  (`mesa-vulkan-drivers`).
- **macOS / Windows:** built by CI (informational), not tried.

Both apps use the same data directory and can run at the same time: settings are written key by
key, the tabs of the two are merged, and history and saved queries are shared. Each shows the
other's changes when it next loads them, not live. The window's place is its own
(`ui.gpui.window`).

`apps/desktop/smoke-test.sh <binary> [screenshot.png]` starts the built binary on a virtual X
display (Xvfb) and checks that it stays up.

## Configuration

Environment variables:

| Variable | Meaning |
|---|---|
| `FATHOM_CONFIG` | Path of the configuration file (default: `fathom.toml` in the data directory) |
| `FATHOM_DATA_DIR` | Where the SQLite settings/history file and the log live (default: the platform data directory) |
| `FATHOM_SECRET_STORE=memory` | Do not use the OS keychain; keep passwords in memory only |
| `FATHOM_LOG` | Log level or filter (default `info`), e.g. `debug` |
| `FATHOM_OLLAMA_URL` | Ollama address (default `http://localhost:11434`) |
| `FATHOM_OPENAI_BASE_URL` | Point the OpenAI provider at a compatible server (vLLM, LM Studio, ...) |

Without configured destinations, exports and scripts go to your Documents folder; existing files are
never overwritten.

### Connection options

Set in the connection dialog's **Advanced** box, one `key=value` per line.

| Database | Option | Meaning |
|---|---|---|
| PostgreSQL | `sslmode` | `disable`, `allow`, `prefer` (default), `require`, `verify-ca`, `verify-full` |
| PostgreSQL | `sslrootcert` | CA certificate file used to verify the server (needed for private CAs) |
| PostgreSQL | `sslcert`, `sslkey` | Client certificate and key (mutual TLS) |
| MySQL / MariaDB | `sslmode`, `sslrootcert`, `sslcert`, `sslkey` | Same meaning as for PostgreSQL (`verify-full` verifies the host name). Default `prefer` uses TLS when the server offers it. MySQL 8+ accounts using `caching_sha2_password` need TLS: with `sslmode=disable` the connection fails with an RSA error |
| ClickHouse | `secure=true` or `sslmode=require`/`verify-ca`/`verify-full` | Use HTTPS (port 8443 unless set). The certificate is always verified against the system's root store. Default: plain HTTP on port 8123 |
| SQLite | `mode=ro` | Open the file read-only |
| SQLite | `create=true` | Create the file if it does not exist (off: a typo is an error) |

For SQLite, put the file path in the **Database** field (Host and User are ignored).

ClickHouse is reached over its HTTP interface (port 8123). The user is `default` unless you set one. ClickHouse has no foreign keys, and `UPDATE`/`DELETE` run as background mutations that report no row count.

The **Read-only** checkbox blocks everything except plain reads before it reaches the database.
It is a syntactic check; for a hard guarantee also use a database user with read-only rights.

## Tests

```sh
cargo test --workspace          # fast; no database or network needed
```

`--workspace` includes the GPUI crates and so needs what they need to build (above); plain
`cargo test` leaves them out. Their UI tests are headless (no display or GPU) and drive pointer
and keyboard against a scripted backend; one runs the whole application on SQLite.
`FATHOM_SCREENSHOTS=<folder> cargo test -p ui-gpui --test screens` renders every screen in both
themes at two sizes (Linux and macOS; needs a Vulkan driver on Linux).

Every integration with a server behind it has a `containers` feature that starts that server with
testcontainers (needs Docker or Podman). `FATHOM_TEST_IMAGE_TAG` picks the server version:

```sh
cargo test -p db-postgres   --features containers     # FATHOM_TEST_IMAGE_TAG=16 for PostgreSQL 16
cargo test -p wiring --features containers           # backups and exports end to end; tools run from the servers' images
cargo test -p db-mysql      --features containers     # FATHOM_TEST_FLAVOR=mariadb, FATHOM_TEST_IMAGE_TAG=11
cargo test -p db-clickhouse --features containers
cargo test -p export-s3     --features containers     # moto S3 emulator and SeaweedFS
```

To use a server you already run, set `FATHOM_TEST_PG_HOST`, `FATHOM_TEST_MYSQL_HOST`,
`FATHOM_TEST_CLICKHOUSE_HOST` or `FATHOM_TEST_S3_ENDPOINT` (with `_PORT`, `_USER`, `_PASSWORD`, `_DB`)
and use `--features integration` instead. ClickHouse needs 19+: CI runs `latest` and the 25.8 LTS.
The LLM adapters are tested against wiremock, SQLite in process.

Every storage adapter passes the shared contract in `testing/test-support` (folders in the plain
`cargo test`). The `memory` tests measure that exports and driver streams need far less memory
than the data they move.

Completion has a timed test (under 5 ms per keystroke with 100,000 columns and a 1,000-line
script, asserted in release builds):
`cargo test --release -p sql-tools --test speed -- --nocapture`.

The web UI's tests are in `web/` (after `apps/sql-wasm/build.sh` and `pnpm install`):

```sh
pnpm lint && pnpm typecheck && pnpm test       # no server or database needed
cargo build -p server && pnpm build && pnpm e2e    # Playwright against the real server
```

The end-to-end tests start PostgreSQL 18, MySQL 8.4, ClickHouse and SeaweedFS (S3) with
testcontainers and give every test a `fathom-server` with a fresh data directory; backups run the
dump tools from the database images with `docker run`, and the AI tests use a fake provider of
their own. `FATHOM_E2E_IMAGE=fathom` runs the server from the container image instead
(`FATHOM_E2E_CONTAINER_CLI=podman` for Podman). They need Chromium for the pinned
Playwright (`pnpm exec playwright install chromium`). With Podman set
`DOCKER_HOST=unix:///run/user/$UID/podman/podman.sock` (and `TESTCONTAINERS_RYUK_DISABLED=true` if
Ryuk does not start). Traces and screenshots of failed tests are in `web/test-results/`.
`FATHOM_SCREENSHOTS=1 pnpm e2e screens` photographs every screen in both themes.

TLS tests additionally need `FATHOM_TEST_PG_TLS_CA` and `FATHOM_TEST_PG_TLS_OTHER_CA` (paths to a
CA that signed the server certificate, and to an unrelated CA); without them they skip.

## Architecture

Clean Architecture in a Cargo workspace; dependencies point inward and a test enforces it
(`testing/test-support/tests/architecture.rs`).

```
core/domain        entities, value objects (no I/O)
core/ports         traits integrations implement, registries
core/sql-tools     pure SQL lexer, completion, signatures, diagnostics, edit statements (also wasm)
apps/sql-wasm      sql-tools for JavaScript editors
core/application   use cases, prompt building
web/               the Vue web UI: speaks the protocol; not part of the Cargo workspace
integrations/      db-*, llm-*, export-*, storage-sqlite, secrets-* (each implements ports; never each other)
db-*          database adapters (postgres, mysql/mariadb, sqlite)   -> implement DatabaseDriver
llm-*         LLM adapters (anthropic, openai, ollama) -> implement LlmProvider
storage       SQLite repositories, OS keychain
ui/client-core    presenter, command/event messages, keymap model, the Gateway seam (no UI framework)
ui/ui-egui        egui views and theme: draws client-core's presenter
ui/ui-gpui        the same on GPUI (shell: apps/desktop)
backends/         backend-local (in-process Gateway), protocol (wire messages), server-http (serves the Gateway over WebSocket)
app           composition root: the only crate that knows concrete types
test-support  fakes and the shared contract suites every adapter must pass
```

**Adding a database:** create `integrations/db/db-<name>` implementing `DatabaseDriver`, run the shared
contract suite from its tests, add it to the workspace, and add one `drivers.register(...)` line in
`apps/wiring/src/lib.rs`. Nothing in `domain`, `application` or a UI crate changes (the SQLite adapter
was added exactly this way). **Adding an LLM provider** is the same with `LlmProvider`.

## Server mode

`fathom-server` runs the same application behind a WebSocket, for web or remote front ends:

```sh
cargo run -p server            # http://127.0.0.1:8787/#token=<printed once on stderr>
```

To use it from a browser, build the web UI and let the server serve it:

```sh
apps/sql-wasm/build.sh                       # needs the wasm32-unknown-unknown target and wasm-bindgen 0.2.130
(cd web && pnpm install --frozen-lockfile && pnpm build)   # Node 22.22+; without pnpm: npx pnpm@10.34.10
FATHOM_WEB_DIR=web/dist cargo run -p server
```

Open the printed address. The page takes the token from `#token=`, removes it from the address bar
and keeps it for that browser tab only (`sessionStorage`); opened without one, it asks. See
[The web UI](#the-web-ui).

Or use the container image, which holds the server, the web app and the database tools:
[`docs/CONTAINER.md`](docs/CONTAINER.md).

It listens on localhost only and refuses other addresses unless `FATHOM_SERVER_ALLOW_REMOTE=1`
(the connection is plain text and carries database passwords: put TLS in front). Every front end
must present the access token (`FATHOM_SERVER_TOKEN`, or `FATHOM_SERVER_TOKEN_FILE` naming a
file that holds it; without either a random one is made and printed once; a token you give is never
printed), and browsers must come
from the server's own origin. Wrong tokens from one address are answered ever more slowly (behind
a reverse proxy, that is the proxy's address). Until its token is accepted a connection may send
one message of at most 16 KiB, and only 64 such connections (16 from one address) may wait at
once. `GET /healthz` answers `ok` without a token, and `fathom-server
healthcheck` asks it, for containers. Files are served with a strict Content-Security-Policy, `nosniff`, no framing,
compression, and caching by name (hashed assets for good, pages never).

### The web UI

A Vue app in [`web/`](web) with what the desktop app has, within a server's limits
([`docs/PARITY.md`](docs/PARITY.md)): connections, the explorer, tabs, the editor with the same
completion, signature help, snippets and underlines (`sql-tools` compiled to WebAssembly, so
nothing is sent while you type), the result grid with row editing, history, saved queries;
storage connections (S3, and what `fathom.toml` declares), exports, `.sql` scripts, backup and
restore, jobs with progress and cancel; the AI assistant and inline suggestions; the command
palette, keyboard shortcuts, settings, and light, dark and system themes.

It follows the desktop's rules: SQL only runs in the database its tab shows, staged edits are
dropped only after you agree, and Refresh repeats plain reads only. When the connection to the
server is lost it says so, reconnects, and opens again what was open. **Nothing is run again**: a
statement that was running is shown as of unknown outcome. Passwords typed in a browser are lost
when the server restarts, so those connections wait until you enter them again.

| Keys | |
|---|---|
| Ctrl/Cmd+Enter, Ctrl/Cmd+Shift+Enter, Ctrl/Cmd+S | run, review staged row changes, save the query |
| Ctrl/Cmd+K, Ctrl/Cmd+Shift+E, Ctrl/Cmd+I | command palette, export the results, ask the AI |
| Alt+Shift+1, Alt+Shift+2, Alt+Shift+H | explorer, results, history and AI panel (the desktop's Ctrl+1, Ctrl+2 and Ctrl+H belong to the browser) |
| Ctrl/Cmd+Shift+F, Ctrl/Cmd+Shift+L | focus mode, reset the layout |
| Ctrl+Space (Option+Space on macOS), Tab, Enter, Esc | suggestions, as on the desktop (above); Tab also accepts an inline one. Esc then Tab leaves the editor |
| Explorer | arrows, Enter, a letter to jump, Shift+F10 for the menu; Ctrl/Cmd+click or Shift+Space picks tables to export together |
| Results | arrows, Space ticks, Enter edits or shows a value, Alt+Enter shows it, Ctrl/Cmd+C copies, Delete marks ticked rows, Alt+Left/Right resizes the column |
| Query tabs | arrows, Delete closes |

`[keys]` in the server's `fathom.toml` changes them, with the desktop's action names; the
"Keyboard shortcuts" dialog shows what is in force and what is wrong in the file.

Panel sizes are kept by the browser; the theme and which panels show are kept on the server, like
the desktop's. Every browser tab keeps its own editor tabs in memory and writes them to the server,
so with two tabs on the same connection the one that wrote last is restored.

To work on it, run a server and `pnpm dev` in `web/` (it passes `/ws` on to
`http://127.0.0.1:8787`, or `FATHOM_DEV_SERVER`). `src/protocol` is the connection (no Vue),
`src/stores` holds the state and rules (a port of `ui/client-core`'s presenter, with its tests),
`src/views` only draws.

### What a server does not allow

A server's files, programs and credentials are not for its front ends. Whatever a front end
sends, also a hand-written message:

- **Storage:** only `s3` connections can be added, edited or tested, with their own access keys
  (not the server's AWS credential chain) and no AWS `profile`. `nfs` and `smb` work only when
  declared in `fathom.toml`. Local folders never, also when declared or saved earlier, and there
  is no default "Local exports" folder.
- **No SQLite:** it is not offered, and saved SQLite connections are refused.
- **No files or sockets:** `sslrootcert`, `sslcert`, `sslkey` and other options that name files,
  and hosts that are paths, are refused. Declared connections may use them.
- **No ambient passwords:** a connection without a password does not pick up the server's
  `PGPASSWORD` or password files.
- **Nothing of the server user's own for the backup tools:** `pg_dump`, `pg_restore` and `psql`
  get no certificate, key, CA, password or service file and no Kerberos ticket that the
  connection does not name (`sslmode=verify-full` checks against the system's roots;
  `verify-ca` needs a CA named in a declared connection). The MySQL and MariaDB clients get no
  login file, ticket or Oracle Cloud key.
- `[backup.tools]` is read from the file only.

The desktop app has none of these limits. A server **can** be told to connect to any host and
port the server reaches (that is what a database client does), so give the token only to people
who may do that.

### Declared connections

`[[connection]]` tables in `fathom.toml` declare connections for the server and the desktop app,
with passwords as a value, `{ env = ... }` or `{ file = ... }`. They have the same id on every
start, cannot be edited in the app, and their passwords are never stored, logged or sent to a
front end. See [`fathom.example.toml`](fathom.example.toml). Without an OS keychain (the usual
case on a server), passwords and keys typed in a front end are kept in memory only, and the front
end says so.

### Jobs on a server

Exports, backups and restores belong to the server: reloading or closing the page does not stop
them, and the next connection is shown the running and recently finished ones (the last 50, until
the server restarts) and can cancel them. The exception is an export that must run in a tab's own
session (see [Exporting](#exporting)): it ends with that session and says so. Closing a
connection in the app still cancels its jobs once no page has it open. Stopping the server
cancels all jobs.

### For front-end developers

- The messages are JSON over `GET /ws`. Their TypeScript types are generated from the Rust types
  into [`backends/protocol/typescript/protocol.ts`](backends/protocol/typescript/protocol.ts),
  with an example of every message in `backends/protocol/fixtures/`. Regenerate with
  `FATHOM_UPDATE=1 cargo test -p protocol`; a test fails when they are out of date.
- 64-bit integers that are data (cells, counts, sizes) and decimals are **strings**; bytes are
  base64; `NaN` and infinities are strings.
- A frame over 256 KiB arrives as `Chunk` pieces; progress and streaming text may come between
  them, and the server reads commands while it sends.
- `apps/sql-wasm` is completion, signature help, diagnostics, highlighting and statement
  classification as WebAssembly, with UTF-16 offsets. Build it with `apps/sql-wasm/build.sh`
  (needs the `wasm32-unknown-unknown` target and `wasm-bindgen` 0.2.130) and test it with
  `node --test apps/sql-wasm/tests/node.test.mjs`.

## Quality gates (CI)

Every push to any branch and every pull request runs the `CI` workflow; the badge above reflects it.

| Job | What it checks |
|---|---|
| Format | `cargo fmt --check` |
| Lint | `cargo clippy --all-targets --all-features -D warnings` (no `unwrap`/`expect` outside tests); the GPUI crates have their own job |
| Tests | `cargo test --workspace`, including the architecture test that enforces the layer rules |
| GPUI desktop | Lint and headless UI tests of `ui-gpui` and `desktop`, with a build cache of their own |
| GPUI smoke test | Informational: the real binary under Xvfb with software Vulkan, and screenshots of every screen (uploaded) |
| Coverage | `cargo llvm-cov` over the unit **and** database integration tests; uploaded to Codecov. egui drawing code and `main()` are excluded (not testable without a display); the GPUI crates are not measured |
| Integration | One job per integration, started with testcontainers: the shared driver contract (and, for PostgreSQL and MySQL/MariaDB, whole exports from a session with state) against PostgreSQL 18 and 16, MySQL 8.4 and 9, MariaDB 11, ClickHouse latest and 25.8, S3 (moto) and S3 (SeaweedFS). On pull requests only the integrations whose crate changed run (changes to `core/`, `testing/` or the build files run all) |
| sql-wasm | The WebAssembly module built with the pinned `wasm-bindgen` and tested in Node (size and time per call), and the protocol fixtures type-checked against the generated TypeScript |
| Web UI | ESLint, `vue-tsc`, Vitest and the production build |
| Web UI (end to end) | Playwright in Chromium against the real server with PostgreSQL, MySQL, ClickHouse and SeaweedFS; traces and screenshots are uploaded when a test fails |
| Container image | The image is built (not published), its compose example started and checked through the TLS proxy (`docker/smoke-test.sh`), and the backup and restore tests run against the image |
| Dependencies | `cargo-deny`: security advisories, licences, banned and unknown sources (also weekly) |
| Build (macOS, Windows), also of `desktop` | Informational until proven green |

Dependabot keeps the workflow actions and Rust dependencies current. To enable the coverage badge, add
the repository to [Codecov](https://codecov.io) and set the `CODECOV_TOKEN` secret; to make the checks
mandatory, require them in the branch protection rules of `main`.

## Releasing

1. Set the new version in `Cargo.toml` (`[workspace.package] version`) and merge it.
2. Push a tag `vX.Y.Z` (for example `v0.2.0`; a suffix such as `-rc.1` makes a pre-release), **or**
   open Actions > Release > *Run workflow* on `main` and type the tag: the workflow then creates
   the tag on that commit itself (no local checkout needed).
3. The `Release` workflow runs the full CI, checks that the tag equals the crate version, builds Linux
   (x86_64), macOS (Apple Silicon and Intel) and Windows (x86_64), and attaches the archives and
   `SHA256SUMS.txt` to a GitHub release with generated notes.

The binaries are **not code-signed**: macOS Gatekeeper and Windows SmartScreen will warn on first run.

## License

Licensed under the [Apache License, Version 2.0](LICENSE).
