# Fathom

[![CI](https://github.com/merkio/fathom/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/merkio/fathom/actions/workflows/ci.yml)
[![Coverage](https://codecov.io/gh/merkio/fathom/graph/badge.svg)](https://codecov.io/gh/merkio/fathom)
[![Dependencies](https://deps.rs/repo/github/merkio/fathom/status.svg)](https://deps.rs/repo/github/merkio/fathom)
[![Release](https://img.shields.io/github/v/release/merkio/fathom?include_prereleases&sort=semver)](https://github.com/merkio/fathom/releases)
[![License](https://img.shields.io/github/license/merkio/fathom)](LICENSE)

A database client written in Rust, for **PostgreSQL, MySQL/MariaDB, ClickHouse and SQLite**: as a
desktop app, or as a server you open in a browser. New databases and LLM providers plug in as
separate crates.

- Browse every database of a server; each query tab has its own.
- An SQL editor with **offline, schema-aware completion**: fuzzy matching, joins from foreign
  keys, snippets, signature help and underlines under names that do not exist.
- A result grid with row editing that shows every change before it is applied.
- **Exports of any size** (CSV, JSON, SQL, Parquet) to a folder, Amazon S3 or a mounted share.
- **Backup and restore** with the databases' own tools.
- An optional AI assistant (Anthropic, OpenAI-compatible servers, Ollama) whose SQL is **never
  run automatically**.

> Under development. [`PROGRESS.md`](PROGRESS.md) says what has been verified, and against what.
> This README describes `main`; the newest release, 0.2.0, predates most of it.

## Which app to choose

| | Take it when |
|---|---|
| **`fathom-desktop`** (GPUI) | You want a desktop app. It is the main download. It is also the newest: see [Limits](#limits) |
| **`fathom`** (egui) | The GPUI app does not start or draws wrongly on your machine. It needs less of the graphics system |
| **`fathom-server`** (web app) | You want a browser, or the databases are reached from another machine. Linux only |

All three have the same features ([`docs/PARITY.md`](docs/PARITY.md)). The two desktop apps share
their data and can run at the same time (each shows the other's changes when it next loads them).

## Quick start

Releases are on the [releases page](https://github.com/merkio/fathom/releases): take
`fathom-<version>-<platform>` (GPUI), `fathom-egui-...` or `fathom-server-...`. Until a release
made from this code exists, [build from source](docs/DEVELOPMENT.md#build-from-source) with a
recent stable Rust (1.101 or newer for the GPUI app).

### Desktop (GPUI)

```sh
# From a Linux release archive, unpacked:
cp -r bin share ~/.local/ && fathom-desktop
# From source:
cargo run --release -p desktop
```

Linux needs Vulkan (a loader and a driver) and a few window-system libraries. Debian/Ubuntu:
`sudo apt install libvulkan1 mesa-vulkan-drivers libxkbcommon-x11-0 libxcb1 libwayland-client0 libfontconfig1`.
macOS: open `Fathom.app`; it is not signed by a developer, so first run
`xattr -dr com.apple.quarantine Fathom.app`. Windows: run `fathom-desktop.exe` (Direct3D 11);
SmartScreen warns once.

### Desktop (egui)

```sh
cargo run --release -p app      # or, from a release archive: bin/fathom
```

Linux needs OpenGL or Vulkan and `libxkbcommon-x11-0` (Debian/Ubuntu:
`sudo apt install libxkbcommon-x11-0 libgl1 libegl1`).

### First steps (both)

1. **New connection** (or **Add a database instance**): engine, host, user, password. Leave the
   database empty to see all of them.
2. Pick the databases to show, then choose one next to the connection name above the editor.
3. Type `SELECT * FROM ` and a few letters of a table; **Tab** accepts, **Ctrl+Enter** runs.
4. Double-click a cell to change it, then **Review & apply**.
5. **Ctrl+K** finds every command, table and saved query.

### Web app

From a release archive, unpacked:

```sh
FATHOM_WEB_DIR=web bin/fathom-server      # prints the address to open, with its token
```

Or build the container image, which also holds the backup tools
([`docs/CONTAINER.md`](docs/CONTAINER.md) has the compose example with TLS):

```sh
docker build -t fathom .
docker run --rm -p 127.0.0.1:8787:8787 -e FATHOM_SERVER_ALLOW_REMOTE=1 \
  -v fathom-data:/data --read-only --tmpfs /tmp --cap-drop ALL fathom
```

The container prints its token in a `http://0.0.0.0:8787/#token=...` address: open it as
`http://127.0.0.1:8787/#token=...`. The server listens on this machine only unless told otherwise; read [Security](#security) before
changing that. [`docs/SERVER.md`](docs/SERVER.md) covers the web app, its keys and what a server
does not allow.

## Servers and databases

A connection is a **server**. The database is optional: it is only where the connection starts.
The explorer lists every database your credentials allow (**All databases** adds system ones and
those you may not open), **Manage...** chooses which to show, and each query tab says which
database it runs in. Tabs come back when you connect again. Several servers can be open side by
side; nothing runs across servers.

| Engine | Notes |
|---|---|
| PostgreSQL | One session per database, opened when needed |
| MySQL, MariaDB | `USE name` switches the tab |
| ClickHouse | Over HTTP(S); no foreign keys; row edits are mutations, without transactions |
| SQLite | A file, in the **Database** field (not on a server) |

More: [`docs/USING.md`](docs/USING.md) (completion, editing rows, saved queries, connection
options, TLS).

## Backup and restore

Right-click a server or database (or `Ctrl+K`) to **Back up** to a storage connection, and
**Restore a backup** from one. Backups are full, schema-only or data-only, optionally of chosen
tables, and carry a manifest with a checksum.

- PostgreSQL and MySQL/MariaDB need the database's client tools (`pg_dump`, `pg_restore`, `psql`;
  `mysqldump`, `mysql`; or the MariaDB ones), on `PATH` or set under `[backup.tools]` in
  `fathom.toml`, where a tool may be a container command. SQLite and ClickHouse need none.
- A restore goes into a new or empty database. Overwriting one needs its name typed; read-only
  connections refuse. It runs the SQL in the backup: restore only backups you trust.
- **Fathom does not encrypt backups.** Protect the storage.

More: [Backup and restore](docs/USING.md#backup-and-restore).

## Storage

Exports, `.sql` scripts and backups go to a **storage connection**: a local folder, Amazon S3 or
an S3-compatible service, or an SMB/NFS share your operating system has mounted. Add them under
**Storage connections**, or declare them in `fathom.toml`. Without any, a "Local exports" folder
(your documents folder) is offered. An existing file is never overwritten, a file appears only
when complete, and nothing is deleted without your say.

Exports stream, so their size does not depend on memory. More:
[Exporting](docs/USING.md#exporting), [S3 permissions](docs/USING.md#s3-permissions-and-encryption).

## Security

**Secrets.** Database passwords, storage keys and AI keys are stored only in the operating
system's keychain (Keychain, Credential Manager, Secret Service). Without one they stay in memory
and are asked for again, and Fathom says so. They are not written to its files or logs; dump tools
get them through their environment or a private temporary file, never on a command line. SQL text,
result data and prompts are not logged. Query history, saved queries and editor tabs **are** kept,
unencrypted, in Fathom's data directory.

**What leaves your machine.**

| Feature | What is sent | Default |
|---|---|---|
| Database, storage | Only to what you configured | n/a |
| AI assistant | The SQL dialect, your schema (table and column names, types, keys; **no data**) and your text. "Show what is sent" shows the exact prompt | Only when you click Ask |
| Result rows to the AI | At most 5 rows of the current result, only if you tick the box for that request | Off |
| Inline suggestions | The text around your cursor and the pruned schema, after each pause in typing | **Off**; each connection can override |

Ollama on `localhost` (its default address) keeps everything on this machine.

**Running SQL.** Nothing generated is run by itself. The **Read-only** setting of a connection
blocks everything but plain reads; it reads the statement's text, so for a guarantee also use a
database user that may only read.

**The server** has one user with one access token and listens on localhost. It serves plain HTTP:
to reach it from elsewhere put TLS in front (`FATHOM_SERVER_ALLOW_REMOTE=1` says you have).
Whoever holds the token can make the server connect to any host it reaches. What its front ends
may not do, such as name files or programs on it, is listed in
[`docs/SERVER.md`](docs/SERVER.md#what-a-server-does-not-allow).

**Releases** are not code-signed; each comes with SHA-256 checksums.

## Configuration

Everything can be set up in the app. A `fathom.toml` can additionally declare connections and
storage, say where the backup tools are and change keyboard shortcuts:
[`fathom.example.toml`](fathom.example.toml) documents every setting. It is read from Fathom's
data directory:

| System | Data directory (settings, history, log) |
|---|---|
| Linux | `~/.local/share/fathom` |
| macOS | `~/Library/Application Support/fathom` |
| Windows | `%APPDATA%\fathom\data` |

| Variable | Meaning |
|---|---|
| `FATHOM_CONFIG` | Path of `fathom.toml` |
| `FATHOM_DATA_DIR` | Another data directory |
| `FATHOM_SECRET_STORE=memory` | Do not use the keychain |
| `FATHOM_LOG` | Log level or filter (default `info`) |
| `FATHOM_OLLAMA_URL` | Ollama's address (default `http://localhost:11434`) |
| `FATHOM_OPENAI_BASE_URL` | A server compatible with OpenAI's API (vLLM, LM Studio, ...) |
| `FATHOM_SERVER_BIND` | Server: address to listen on (default `127.0.0.1:8787`) |
| `FATHOM_SERVER_ALLOW_REMOTE=1` | Server: allow an address beyond localhost |
| `FATHOM_SERVER_TOKEN`, `FATHOM_SERVER_TOKEN_FILE` | Server: the access token |
| `FATHOM_WEB_DIR` | Server: the web app's files |

**Upgrading** keeps your data: the file is upgraded in place on first start. An older version
then refuses to open it (`database schema version ... is newer than supported`), and leaves it
alone; copy the data directory before upgrading if you may want to go back.

## Limits

- **The GPUI app is new.** It has been tried on Linux with software rendering only: not on a real
  graphics card, not with an input method or screen reader, and its macOS and Windows builds have
  been compiled but never run. The egui app's macOS and Windows builds have not been tried
  either.
- No schedules or automatic clean-up of backups, no user accounts, no copying between servers, no
  SSH tunnels, no encryption of files by Fathom.
- Not tried against real AWS, real NFS or SMB mounts, or real AI providers.
- Backups are tested up to a few hundred MB; ClickHouse has no snapshot across tables; chosen
  PostgreSQL tables come without the types they use.
- In the web app, two browser tabs on one connection overwrite each other's saved editor tabs.

The full list, per feature, is in [`PROGRESS.md`](PROGRESS.md) and [`docs/USING.md`](docs/USING.md).

## More documentation

| | |
|---|---|
| [`docs/USING.md`](docs/USING.md) | How completion, editing, exporting, backups, storage, shortcuts and connection options behave |
| [`docs/SERVER.md`](docs/SERVER.md) | The server and the web app |
| [`docs/CONTAINER.md`](docs/CONTAINER.md) | The container image |
| [`docs/DEVELOPMENT.md`](docs/DEVELOPMENT.md) | Building, tests, architecture, CI, releasing |
| [`docs/PARITY.md`](docs/PARITY.md) | What each front end has |

## License

Licensed under the [Apache License, Version 2.0](LICENSE). Release archives carry the licences of
everything compiled into them.
