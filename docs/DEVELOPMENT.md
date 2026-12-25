# Working on Fathom

`CLAUDE.md` holds the rules, `PLAN.md` the plan and `PROGRESS.md` what has been verified.

## Build from source

A recent stable Rust toolchain (`rust-toolchain.toml` selects it).

```sh
cargo run --release -p app        # the egui desktop app, `fathom`
cargo run --release -p desktop    # the GPUI desktop app, `fathom-desktop`
cargo run --release -p server     # fathom-server (see SERVER.md for the web app)
```

The GPUI crates (`ui/ui-gpui`, `apps/desktop`) are left out of the workspace's default members:
a plain `cargo build` or `cargo test` does not build them; name them with `-p` or use
`--workspace`. They need Rust 1.101 or newer, and on Linux these packages to build
(Debian/Ubuntu):

```sh
sudo apt install libxcb1-dev libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev \
    libfontconfig-dev libfreetype-dev
```

A release build of `fathom-desktop` takes about three minutes on 16 threads.

The web app needs the `wasm32-unknown-unknown` target, `wasm-bindgen` 0.2.130 and Node 22.22 or
newer (without pnpm: `npx pnpm@10.34.10`):

```sh
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli --version 0.2.130 --locked
apps/sql-wasm/build.sh
(cd web && pnpm install --frozen-lockfile && pnpm build)
```

## Tests

```sh
cargo test --workspace          # fast; no database or network needed
```

`--workspace` includes the GPUI crates and so needs what they need to build. Their UI tests are
headless (no display or GPU) and drive pointer and keyboard against a scripted backend; one runs
the whole application on SQLite. The egui views have headless tests too (`ui/ui-egui/src/views/tests.rs`).
`FATHOM_SCREENSHOTS=<folder> cargo test -p ui-gpui --test screens` renders every GPUI screen in
both themes at two sizes (Linux and macOS; needs a Vulkan driver on Linux).

### Against real servers

Every integration with a server behind it has a `containers` feature that starts that server with
testcontainers (needs Docker or Podman). `FATHOM_TEST_IMAGE_TAG` picks the server version:

```sh
cargo test -p db-postgres   --features containers     # FATHOM_TEST_IMAGE_TAG=16 for PostgreSQL 16
cargo test -p db-mysql      --features containers     # FATHOM_TEST_FLAVOR=mariadb FATHOM_TEST_IMAGE_TAG=11
cargo test -p db-clickhouse --features containers
cargo test -p export-s3     --features containers     # moto S3 emulator and SeaweedFS
cargo test -p wiring        --features containers     # backups and exports end to end
```

With Podman set `DOCKER_HOST=unix:///run/user/$UID/podman/podman.sock` (and
`TESTCONTAINERS_RYUK_DISABLED=true` if Ryuk does not start). The backup tests run the dump tools
from the servers' own images.

To use a server you already run, set `FATHOM_TEST_PG_HOST`, `FATHOM_TEST_MYSQL_HOST`,
`FATHOM_TEST_CLICKHOUSE_HOST` or `FATHOM_TEST_S3_ENDPOINT` (with `_PORT`, `_USER`, `_PASSWORD`,
`_DB`) and use `--features integration` instead. ClickHouse needs 19 or newer: CI runs `latest`
and the 25.8 LTS. TLS tests additionally need `FATHOM_TEST_PG_TLS_CA` and
`FATHOM_TEST_PG_TLS_OTHER_CA` (a CA that signed the server certificate, and an unrelated one);
without them they skip. One test, of the OS keychain, is `#[ignore]`d because CI has none:
`cargo test -p secrets-keyring -- --ignored` on a desktop with a keychain.

The LLM adapters are tested against wiremock, SQLite in process. Every storage adapter passes the
shared contract in `testing/test-support`; the `memory` tests measure that exports and driver
streams need far less memory than the data they move. Completion has a timed test (under 5 ms per
keystroke with 100,000 columns and a 1,000-line script, asserted in release builds):
`cargo test --release -p sql-tools --test speed -- --nocapture`.

`apps/wiring/tests/upgrade.rs` opens data written by the last release
(`apps/wiring/tests/fixtures/v0.2.0.sqlite`). When a release changes what is stored, add a
fixture written by it.

### The GPUI journey

The real `fathom-desktop` binary, driven by pointer and keyboard on a virtual X display, against
PostgreSQL, MySQL, ClickHouse and SeaweedFS in containers: add a server, switch database,
complete, run, edit a row, export to a folder and S3, back up, restore into a new database. It
needs Docker or Podman, Xvfb and a Vulkan driver (Mesa's lavapipe will do).

```sh
cargo test -p desktop --features journey --test journey -- --test-threads=1
```

`FATHOM_JOURNEY_OUTPUT=<folder>` keeps a screenshot of a failed journey (needs ImageMagick).
It uses gpui-kit's in-process driver (the `ui-driver` feature), which gives whoever can set
`GPUI_KIT_DRIVER` control of the window: it does not compile without debug assertions,
`testing/test-support/tests/release.rs` checks that nothing else switches it on, and the release
workflow looks for it in the binary it built.

`apps/desktop/smoke-test.sh <binary> [screenshot.png]` only starts a built binary on Xvfb and
checks that it stays up.

### The web app

After `apps/sql-wasm/build.sh` and `pnpm install`, in `web/`:

```sh
pnpm lint && pnpm typecheck && pnpm test                # no server or database needed
cargo build -p server && pnpm build && pnpm e2e         # Playwright against the real server
```

The end-to-end tests start PostgreSQL 18, MySQL 8.4, ClickHouse and SeaweedFS with
testcontainers and give every test a `fathom-server` with a fresh data directory; backups run the
dump tools from the database images, and the AI tests use a fake provider of their own.
`FATHOM_E2E_IMAGE=fathom` runs the server from the container image instead
(`FATHOM_E2E_CONTAINER_CLI=podman` for Podman). They need Chromium for the pinned Playwright
(`pnpm exec playwright install chromium`). Traces and screenshots of failed tests are in
`web/test-results/`. `screens.spec.ts`, which photographs every screen in both themes, is skipped
unless asked for: `FATHOM_SCREENSHOTS=1 pnpm e2e screens`.

## Architecture

Clean Architecture in a Cargo workspace; dependencies point inward and a test enforces it
(`testing/test-support/tests/architecture.rs`).

```
core/domain          entities, value objects (no I/O)
core/ports           traits integrations implement, registries
core/sql-tools       pure SQL lexer, completion, signatures, diagnostics, edit statements (also wasm)
core/application     use cases, prompt building
integrations/        db-*, llm-*, export-*, storage-sqlite, secrets-*, tool-*
                     (each implements ports; never each other)
ui/client-core       presenter, command/event messages, keymap model, the Gateway seam
ui/ui-egui           egui views and theme: draws client-core's presenter
ui/ui-gpui           the same on GPUI
backends/            backend-local (in-process Gateway), protocol (wire messages),
                     server-http (WebSocket host), backend-remote (native WebSocket client)
apps/wiring          composition root: the only crate that knows concrete types
apps/app             egui shell (`fathom`)
apps/desktop         GPUI shell (`fathom-desktop`)
apps/server          `fathom-server`
apps/sql-wasm        sql-tools for JavaScript
web/                 the Vue web app: speaks the protocol; not part of the Cargo workspace
testing/             fakes and the contract suites every adapter must pass
packaging/           what the release workflow packs
```

**Adding a database:** create `integrations/db/db-<name>` implementing `DatabaseDriver` (and
`BackupEngine`), run the shared contract suites from its tests, add it to the workspace and add the
registration lines in `apps/wiring/src/lib.rs`. Nothing in `domain`, `application` or a UI crate
changes. **Adding an LLM provider** is the same with `LlmProvider`.

## Front-end developers

- The messages are JSON over `GET /ws`. Their TypeScript types are generated from the Rust types
  into [`backends/protocol/typescript/protocol.ts`](../backends/protocol/typescript/protocol.ts),
  with an example of every message in `backends/protocol/fixtures/`. Regenerate with
  `FATHOM_UPDATE=1 cargo test -p protocol`; a test fails when they are out of date. A change to a
  message bumps `protocol::VERSION`.
- 64-bit integers that are data (cells, counts, sizes) and decimals are **strings**; bytes are
  base64; `NaN` and infinities are strings.
- A frame over 256 KiB arrives as `Chunk` pieces; progress and streaming text may come between
  them, and the server reads commands while it sends.
- `apps/sql-wasm` is completion, signature help, diagnostics, highlighting and statement
  classification as WebAssembly, with UTF-16 offsets. Test it with
  `node --test apps/sql-wasm/tests/node.test.mjs`.
- In `web/`, run a server and `pnpm dev` (it passes `/ws` on to `http://127.0.0.1:8787`, or
  `FATHOM_DEV_SERVER`). `src/protocol` is the connection (no Vue), `src/stores` holds the state
  and rules (a port of `ui/client-core`'s presenter, with its tests), `src/views` only draws. A
  rule changed in the presenter is changed in the stores too.
- [`PARITY.md`](PARITY.md) lists what every front end has.

## CI

Every push and pull request runs the `CI` workflow.

| Job | What it checks |
|---|---|
| Format | `cargo fmt --check` |
| Lint | `cargo clippy --all-targets --all-features -D warnings` (no `unwrap`/`expect` outside tests), without the GPUI crates |
| Tests | `cargo test --workspace`, without the GPUI crates, including the architecture and release guards |
| GPUI desktop | Lint and headless UI tests of `ui-gpui` and `desktop`, with a build cache of their own |
| GPUI desktop journey | The journey above, on software Vulkan |
| GPUI smoke test | Informational: the real binary under Xvfb, and screenshots of every screen (uploaded) |
| Coverage | `cargo llvm-cov` over unit and database integration tests, to Codecov; egui views and `main()` excluded, GPUI crates not measured |
| Integration | One job per integration with testcontainers: PostgreSQL 18 and 16, MySQL 8.4 and 9, MariaDB 11, ClickHouse latest and 25.8, S3 (moto and SeaweedFS). On pull requests only those whose crate changed (changes to `core/`, `testing/` or the build files run all) |
| sql-wasm | The WebAssembly module with the pinned `wasm-bindgen`, tested in Node, and the protocol fixtures type-checked against the TypeScript |
| Web UI, end to end | ESLint, `vue-tsc`, Vitest, build; Playwright in Chromium against the real server |
| Container image | Built (not published), its compose example checked through the TLS proxy, and the backup tests run against it |
| Dependencies | `cargo-deny`: advisories, licences, banned and unknown sources (also weekly) |
| Build (macOS, Windows) | Informational, for both desktop apps |

## Releasing

1. Set the new version in `Cargo.toml` (`[workspace.package] version`) and in
   `web/package.json`, update `packaging/release-notes.md` and merge.
2. Push a tag `vX.Y.Z` (a suffix such as `-rc.1` makes a pre-release), **or** open
   Actions > Release > *Run workflow* on `main` and type the tag: the workflow then creates the
   tag on that commit.
3. The `Release` workflow runs the full CI, checks that the tag equals the crate version, builds
   both desktop apps for Linux (x86_64), macOS (Apple Silicon and Intel) and Windows (x86_64) and
   the server with the web app for Linux, packs them with the licences of what is compiled in
   (`packaging/package.sh`), and attaches the archives and `SHA256SUMS.txt` to a GitHub release
   with the notes of `packaging/release-notes.md`.

A pull request that changes the release workflow or `packaging/` runs it as a dry run: it builds
and packs everything and publishes nothing. The binaries are not code-signed.
