# Fathom in a container

The `Dockerfile` at the repository root builds one image with `fathom-server`, the web app and the
client tools backups need: PostgreSQL 18 (`pg_dump`, `pg_restore`, `psql`), MySQL 9.7 LTS (`mysql`,
`mysqldump`) and MariaDB 11.8 (`mariadb`, `mariadb-dump`). ClickHouse needs none. It is about
300 MB and is **not published anywhere**: build it yourself.

```sh
docker build -t fathom .
podman build --format docker -t fathom .     # "docker" keeps the health check
```

## Try it: the compose example

`docker/compose.yaml` runs Fathom behind nginx with TLS, with a PostgreSQL to work with and an S3
server (SeaweedFS) for exports and backups.

```sh
cp docker/example.env docker/.env            # and change the passwords
docker/make-secrets.sh                       # an access token and a self-signed certificate
docker compose -f docker/compose.yaml up -d --build
```

Open <https://localhost:8443>, accept the certificate and sign in with the token in
`docker/secrets/fathom_token`. `docker/smoke-test.sh` starts the same example, checks it through
the proxy (page, WebSocket, token and Origin checks, a query, an export, a backup and a restore) and
inside (user, read-only root, health, tools), and removes it again; CI runs it.

## Running it

```sh
docker run --rm \
  -p 127.0.0.1:8787:8787 \
  -e FATHOM_SERVER_ALLOW_REMOTE=1 \
  -e FATHOM_SERVER_TOKEN="$(openssl rand -hex 32)" \
  -v "$PWD/fathom.toml:/etc/fathom/fathom.toml:ro" \
  -v fathom-data:/data \
  --read-only --tmpfs /tmp --cap-drop ALL \
  fathom
```

| What | How |
|---|---|
| Listening beyond localhost | A container can only be reached if the server listens on more than its own localhost, so the image sets `FATHOM_SERVER_BIND=0.0.0.0:8787` — and **the server refuses to start** until you also set `FATHOM_SERVER_ALLOW_REMOTE=1`. That is deliberate: the connection carries database passwords and query results in plain text, so say yes only with TLS in front (below), or with the port published on `127.0.0.1` for this machine alone |
| Token | `FATHOM_SERVER_TOKEN`, or `FATHOM_SERVER_TOKEN_FILE` naming a mounted secret (readable by uid 10001). With neither, a random one is made and printed in the log as a ready-to-open URL. A token you give is never printed |
| Configuration | Mount `fathom.toml` at `/etc/fathom/fathom.toml` (optional): declared connections, storage, shortcuts. See `fathom.example.toml`; passwords can come from environment variables or mounted files |
| Data | `/data` (a volume): saved connections, history, saved queries, tabs, the log. Passwords and keys typed in the web app are kept in memory only |
| User | uid and gid 10001, not root |
| File system | Runs with a read-only root file system; give it a tmpfs at `/tmp` (the dump tools' temporary files) and the `/data` volume |
| Health | The image's health check runs `fathom-server healthcheck`; `GET /healthz` answers `ok` |
| SELinux | Add `z` to bind mounts (`:ro,z`), as the compose example does |

## TLS behind a reverse proxy

`fathom-server` does not terminate TLS. Put a reverse proxy (or a tunnel) in front.
`docker/nginx.conf` is a tested example. Whatever proxy you use:

- pass the WebSocket upgrade on for `/ws` (`Upgrade` and `Connection` headers, HTTP/1.1);
- pass `Host` on **as the browser sent it, with the port**: the server accepts a WebSocket only
  when its `Origin` matches the `Host`, so that a page on another site cannot use it;
- do not time a quiet connection out before the server's ping (every 30 seconds);
- publish only the proxy; do not publish the server's port.

Behind a proxy every wrong token counts against the proxy's address, so someone guessing slows
everyone's sign-in down.

## Backups

The image's tools are used as they are: no `[backup.tools]` is needed. A dump tool must not be older
than the server, so a MySQL innovation release newer than 9.7 needs a newer client (set
`[backup.tools]`, or change `MYSQL_SERIES` when building). WebAuthn database accounts are not
supported by the bundled MySQL client. Fathom does not encrypt backups.

## What the image redistributes, and under which licences

Building the image puts other people's software in it. It is not published; if you pass the image on,
you are redistributing all of this, and for the GPL parts you must also be able to give the
corresponding source (Debian's source packages, and MySQL's downloads).

| Part | Licence | Where in the image |
|---|---|---|
| Fathom | Apache-2.0 | `/usr/share/doc/fathom/LICENSE` |
| Rust crates in `fathom-server` and `sql-wasm` (about 340) | Mostly MIT and/or Apache-2.0; also Unicode-3.0, BSD-2-Clause, BSD-3-Clause, ISC, Zlib, MPL-2.0 (one crate, unmodified) and a few others, all on the allow list in `deny.toml` | `/usr/share/doc/fathom/third-party/rust/` (each crate's own files; a few ship none, then `CRATE.txt` names the licence, whose text is in `_texts/`) |
| npm packages in the web app | MIT; the Inter and JetBrains Mono fonts OFL-1.1 | `/usr/share/doc/fathom/third-party/web/` |
| PostgreSQL client and `libpq` (apt.postgresql.org) | PostgreSQL Licence | `/usr/share/doc/postgresql-client-18/`, `/usr/share/doc/libpq5/` |
| MariaDB client (Debian) | GPL-2.0 | `/usr/share/doc/mariadb-client/` |
| MySQL client and authentication plugins (repo.mysql.com) | GPL-2.0 with the Universal FOSS Exception 1.0 | `/usr/share/doc/fathom/third-party/mysql-client/` |
| Debian base system and libraries | Each package's own (GPL, LGPL, BSD, MIT, Apache-2.0, OpenSSL's Apache-2.0, ...) | `/usr/share/doc/<package>/copyright`, `/usr/share/common-licenses/` |

nginx, PostgreSQL and SeaweedFS in the compose example are pulled from their own images and are not
part of Fathom's.
